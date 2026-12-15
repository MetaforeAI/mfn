const std = @import("std");
const t = std.testing;
const json = @import("json.zig");
const frame = @import("frame.zig");
const output = @import("output.zig");
const response = @import("response.zig");

test "strict JSON depth arrays objects and node budgets reject before tree" {
    var depth: [65]u8 = undefined;
    @memset(depth[0..32], '[');
    depth[32] = '0';
    @memset(depth[33..], ']');
    try json.preflight(t.allocator, &depth);
    const too_deep = "[" ++ "[" ** 32 ++ "0" ++ "]" ** 33;
    try t.expectError(error.InvalidJson, json.preflight(t.allocator, too_deep));
    const wide = "[" ++ "0," ** 8192 ++ "0]";
    try t.expectError(error.InvalidJson, json.preflight(t.allocator, wide));
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    var object: std.json.ObjectMap = .empty;
    for (0..129) |id| try object.put(arena.allocator(), try std.fmt.allocPrint(arena.allocator(), "{d}", .{id}), .null);
    const bytes = try std.json.Stringify.valueAlloc(arena.allocator(), std.json.Value{ .object = object }, .{});
    try t.expectError(error.InvalidJson, json.preflight(t.allocator, bytes));
    const nodes = "[" ++ ("[" ++ "0," ** 8191 ++ "0],") ** 7 ++ "[" ++ "0," ** 8191 ++ "0]]";
    try t.expectError(error.InvalidJson, json.preflight(t.allocator, nodes));
}

test "frame fragmentation and coalescing preserve first-byte clocks" {
    const encoded = try frame.encode(t.allocator, "{\"text\":\"🧠\\n\\\"\"}");
    defer t.allocator.free(encoded);
    for (1..encoded.len) |split| {
        var decoder: frame.Decoder = .{ .allocator = t.allocator };
        defer decoder.deinit();
        const first = try decoder.push(encoded[0..split], 100, 100);
        try t.expect(first.frame == null);
        const second = try decoder.push(encoded[split..], 200, 200);
        defer t.allocator.free(second.frame.?.bytes);
        try t.expectEqual(100, second.frame.?.first_byte_ns);
        try t.expectEqualStrings(encoded[4..], second.frame.?.bytes);
    }
    const pair = try std.mem.concat(t.allocator, u8, &.{ encoded, encoded });
    defer t.allocator.free(pair);
    var decoder: frame.Decoder = .{ .allocator = t.allocator };
    defer decoder.deinit();
    const one = try decoder.push(pair, 1000, 1000);
    defer t.allocator.free(one.frame.?.bytes);
    try t.expectEqual(encoded.len, one.consumed);
    const two = try decoder.push(pair[one.consumed..], 1000, 2000);
    defer t.allocator.free(two.frame.?.bytes);
    try t.expectEqual(1000, two.frame.?.first_byte_ns);
}

test "bad frame lengths and incomplete frame deadlines poison the connection" {
    for ([_]u32{ 0, json.max_bytes + 1 }) |length| {
        var decoder: frame.Decoder = .{ .allocator = t.allocator };
        defer decoder.deinit();
        var header: [4]u8 = undefined;
        std.mem.writeInt(u32, &header, length, .little);
        try t.expectError(error.InvalidFrameLength, decoder.push(&header, 0, 0));
        try t.expectError(error.PoisonedConnection, decoder.push("a", 1, 1));
    }
    var decoder: frame.Decoder = .{ .allocator = t.allocator };
    defer decoder.deinit();
    try decoder.checkDeadline(100 * std.time.ns_per_s); // No first byte yet.
    _ = try decoder.push(&.{1}, 100, 100);
    try t.expectError(error.FrameTimeout, decoder.checkDeadline(100 + 5 * std.time.ns_per_s));
    try t.expectError(error.PoisonedConnection, decoder.push("a", 101, 101));
}

test "full 6 MiB frames are bounded and survive fragmented decoding" {
    const body = try t.allocator.alloc(u8, 6 * 1024 * 1024);
    defer t.allocator.free(body);
    @memset(body, 'x');
    const bytes = try frame.encode(t.allocator, body);
    defer t.allocator.free(bytes);
    var decoder: frame.Decoder = .{ .allocator = t.allocator };
    defer decoder.deinit();
    var index: usize = 0;
    while (index < bytes.len) {
        const result = try decoder.push(bytes[index..@min(index + 8191, bytes.len)], 123, 123);
        index += result.consumed;
        if (result.frame) |decoded| {
            defer t.allocator.free(decoded.bytes);
            try t.expectEqual(bytes.len, index);
            try t.expectEqualSlices(u8, body, decoded.bytes);
        }
    }
}

test "response codec preserves full precision escaping correlation and receipt truth" {
    const fixtures = try json.parse(t.allocator, @embedFile("../intent-fixtures.json"));
    defer fixtures.deinit();
    for (fixtures.value.object.get("responses").?.array.items) |value| {
        var arena = std.heap.ArenaAllocator.init(t.allocator);
        defer arena.deinit();
        const result = try json.typed(response.Response, arena.allocator(), value);
        try result.validateFor("fixture");
        try t.expectError(error.Correlation, result.validateFor("wrong"));
        const encoded = try response.encode(arena.allocator(), result, "fixture");
        const decoded = try json.parse(arena.allocator(), encoded);
        defer decoded.deinit();
        try t.expectEqual(value.object.contains("error"), decoded.value.object.contains("error"));
        if (result.receipts.len > 0) try t.expectEqual(9007199254740993, result.receipts[0].sequence);
    }
    try t.expectError(error.MissingReceipt, (response.Response{ .request_id = "a", .status = .committed }).validateFor("a"));
    try t.expectError(error.ResponseTooLarge, output.encode(t.allocator, "\x01" ** 1024, 1024));
}

test "buffered coalesced frames cannot restart their first-byte deadline" {
    const encoded = try frame.encode(t.allocator, "{}");
    defer t.allocator.free(encoded);
    const pair = try std.mem.concat(t.allocator, u8, &.{ encoded, encoded });
    defer t.allocator.free(pair);
    var decoder: frame.Decoder = .{ .allocator = t.allocator };
    defer decoder.deinit();
    const first = try decoder.push(pair, 100, 100);
    defer t.allocator.free(first.frame.?.bytes);
    try t.expectError(error.FrameTimeout, decoder.push(pair[first.consumed..], 100, 100 + 5 * std.time.ns_per_s));
}
