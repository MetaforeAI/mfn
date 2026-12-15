const std = @import("std");
const testing = std.testing;
const model = @import("record.zig");
const json = @import("protocol/json.zig");
const lifecycle = @import("lifecycle.zig");

test "canonical record fixture preserves origin large numbers and f32 bits" {
    const data = try fixtures();
    defer data.deinit();
    for (data.value.object.get("records").?.array.items) |item| {
        const record = try canonical(data.arena.allocator(), item);
        try testing.expectEqualStrings("9007199254740993", record.content_revision);
        try testing.expectEqual(record.created_at_us, record.occurred_at_us);
        try testing.expect(record.session == null);
        try testing.expectEqual(9007199254740993, record.provenance.receipt.sequence);
        try testing.expectEqual(std.math.maxInt(u64), record.access_count);
        try testing.expectEqual(@as(u32, 0x80000000), @as(u32, @bitCast(record.memory.embedding.values[1])));
        try testing.expectEqual(@as(u32, 1), @as(u32, @bitCast(record.memory.embedding.values[2])));
        const encoded = try std.json.Stringify.valueAlloc(testing.allocator, record, .{});
        defer testing.allocator.free(encoded);
        try testing.expect(std.mem.indexOf(u8, encoded, ",-0.0,") != null);
        const repeated = try json.parse(testing.allocator, encoded);
        defer repeated.deinit();
        const repeated_bytes = try std.json.Stringify.valueAlloc(testing.allocator, try canonical(repeated.arena.allocator(), repeated.value), .{});
        defer testing.allocator.free(repeated_bytes);
        try testing.expectEqualSlices(u8, encoded, repeated_bytes);
    }
}

test "invalid canonical record metadata rejects rather than backfills" {
    const data = try fixtures();
    defer data.deinit();
    for (data.value.object.get("invalid_records").?.array.items) |item| {
        // Durability and telemetry are added by the wire read, not stored on the record.
        const name = item.object.get("name").?.string;
        if (std.mem.eql(u8, name, "missing_durability") or std.mem.eql(u8, name, "missing_telemetry")) continue;
        _ = canonical(data.arena.allocator(), item.object.get("record").?) catch continue;
        return error.InvalidRecordAccepted;
    }
}

test "expiry fixture requires an owner-specific origin" {
    const data = try fixtures();
    defer data.deinit();
    const expiry = data.value.object.get("expiry_candidates").?.array.items[0];
    const parsed = try std.json.parseFromValue(lifecycle.ExpiryCandidate, testing.allocator, expiry, .{});
    defer parsed.deinit();
    try parsed.value.validate();
}

test "receipt comparisons use UUID identity and reject invalid vector space names" {
    const data = try fixtures();
    defer data.deinit();
    var current = try canonical(data.arena.allocator(), data.value.object.get("records").?.array.items[0]);
    current.telemetry_receipt.operation_id = "01A16380-0000-7000-8000-000000000001";
    try testing.expectError(model.Invalid, current.validate()); // Later touch reused put identity.
    current.telemetry_receipt.sequence = current.provenance.receipt.sequence;
    try current.validate(); // Equivalent upper-case spelling is the SAME UUID.
    current.memory.embedding.space_id = "caller\n";
    try testing.expectError(error.InvalidIdentifier, current.validate());
}

test "canonical record preserves explicit occurred_at_us and rejects null or quoted values" {
    const data = try fixtures();
    defer data.deinit();
    const a = data.arena.allocator();
    var fields = try data.value.object.get("records").?.array.items[0].object.clone(a);
    _ = fields.swapRemove("durability");
    _ = fields.swapRemove("telemetry");
    try fields.put(a, "occurred_at_us", .{ .number_string = "1680000000000000" });
    const rec = try json.typed(model.Canonical, a, .{ .object = fields });
    try rec.validate();
    try testing.expectEqual(@as(u64, 9007199254740993), rec.created_at_us);
    try testing.expectEqual(@as(u64, 1680000000000000), rec.occurred_at_us);
    try fields.put(a, "occurred_at_us", .null);
    try testing.expectError(error.InvalidJson, json.typed(model.Canonical, a, .{ .object = fields }));
    try fields.put(a, "occurred_at_us", .{ .string = "1680000000000000" });
    try testing.expectError(error.InvalidJson, json.typed(model.Canonical, a, .{ .object = fields }));
}

test "canonical record omits null session on wire and round-trips explicit session" {
    const output = @import("protocol/output.zig");
    const data = try fixtures();
    defer data.deinit();
    const a = data.arena.allocator();
    var fields = try data.value.object.get("records").?.array.items[0].object.clone(a);
    _ = fields.swapRemove("durability");
    _ = fields.swapRemove("telemetry");
    var plain = try json.typed(model.Canonical, a, .{ .object = fields });
    try testing.expect(plain.session == null);
    plain.memory.retention.expires_at_us = null;
    const plain_wire = try output.encode(testing.allocator, plain, json.max_bytes);
    defer testing.allocator.free(plain_wire);
    try testing.expect(std.mem.indexOf(u8, plain_wire, "\"session\"") == null);
    try testing.expect(std.mem.indexOf(u8, plain_wire, "\"expires_at_us\":null") != null);
    var sess: std.json.ObjectMap = .empty;
    try sess.put(a, "kind", .{ .string = "chat" });
    try sess.put(a, "id", .{ .string = "sess-42" });
    try fields.put(a, "session", .{ .object = sess });
    const with_sess = try json.typed(model.Canonical, a, .{ .object = fields });
    try with_sess.validate();
    try testing.expectEqual(.chat, with_sess.session.?.kind);
    try testing.expectEqualStrings("sess-42", with_sess.session.?.id);
    const sess_wire = try output.encode(testing.allocator, with_sess, json.max_bytes);
    defer testing.allocator.free(sess_wire);
    try testing.expect(std.mem.indexOf(u8, sess_wire, "\"session\":{\"kind\":\"chat\",\"id\":\"sess-42\"}") != null);
    try sess.put(a, "id", .{ .string = "" });
    try fields.put(a, "session", .{ .object = sess });
    try testing.expectError(error.InvalidIdentifier, (try json.typed(model.Canonical, a, .{ .object = fields })).validate());
    try fields.put(a, "session", .{ .string = "bad" });
    try testing.expectError(error.InvalidJson, json.typed(model.Canonical, a, .{ .object = fields }));
    try fields.put(a, "session", .null);
    try testing.expect((try json.typed(model.Canonical, a, .{ .object = fields })).session == null);
}

fn canonical(a: std.mem.Allocator, value: std.json.Value) !model.Canonical {
    var fields = try value.object.clone(a);
    _ = fields.swapRemove("durability");
    _ = fields.swapRemove("telemetry");
    const record = try json.typed(model.Canonical, a, .{ .object = fields });
    try record.validate();
    return record;
}

fn fixtures() !std.json.Parsed(std.json.Value) {
    return std.json.parseFromSlice(std.json.Value, testing.allocator, @embedFile("record-fixtures.json"), .{ .parse_numbers = false });
}
