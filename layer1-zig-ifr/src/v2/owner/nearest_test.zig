//! internal.memory.nearest through the owner's wire path: cosine order, scores, no state change.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;

const space = .{ .id = "probe", .dimensions = @as(usize, 3), .mode = "caller" };

fn pool(owner: *Engine) !void {
    const body = try s.request("pool.put", "a", .{ .capacity = @as(usize, 8), .vector_space = space }, &try s.id(), false);
    defer t.allocator.free(body);
    try s.committed(owner, body);
}

fn put(owner: *Engine, memory_id: []const u8, values: []const f32) !void {
    const embedding = .{ .space_id = "probe", .values = values };
    const body = try s.request("memory.put", "a", .{ .memory_id = memory_id, .content = memory_id, .embedding = embedding }, &try s.id(), false);
    defer t.allocator.free(body);
    try s.committed(owner, body);
}

fn cosine(a: []const f32, b: []const f32) f64 {
    var dot: f64 = 0;
    var left: f64 = 0;
    var right: f64 = 0;
    for (a, b) |x, y| {
        dot += @as(f64, x) * y;
        left += @as(f64, x) * x;
        right += @as(f64, y) * y;
    }
    return dot / (@sqrt(left) * @sqrt(right));
}

fn number(value: std.json.Value) !f64 {
    return std.fmt.parseFloat(f64, value.number_string);
}

const stored = [_][3]f32{ .{ 1, 0, 0 }, .{ 0.6, 0.8, 0 }, .{ 0, 1, 0 }, .{ -1, 0, 0 } };
const query = [_]f32{ 1, 0.1, 0 };

test "internal.memory.nearest answers the k nearest stored embeddings in exact cosine order" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try pool(owner);
    // Stored out of id order so that order cannot come from insertion.
    for ([_]usize{ 2, 0, 3, 1 }) |index| {
        var id: [4]u8 = undefined;
        try put(owner, try std.fmt.bufPrint(&id, "{d}", .{index + 1}), &stored[index]);
    }
    const body = try s.request("internal.memory.nearest", "a", .{ .embedding = .{ .space_id = "probe", .values = &query }, .limit = @as(usize, 3), .minimum_score = @as(f64, -1) }, null, false);
    defer t.allocator.free(body);
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    const result = reply.value.object.get("result").?.object;
    const hits = result.get("hits").?.array.items;
    try t.expectEqual(@as(usize, 3), hits.len);
    for (hits, [_][]const u8{ "1", "2", "3" }, [_]usize{ 0, 1, 2 }) |hit, id, index| {
        try t.expectEqualStrings(id, hit.object.get("memory_id").?.string);
        try t.expect(hit.object.get("telemetry") == null);
        try t.expectApproxEqAbs(cosine(&query, &stored[index]), try number(hit.object.get("score").?), 1e-12);
    }
    try t.expectEqualStrings("4", result.get("records_examined").?.number_string);
}

fn stocked(owner: *Engine) !void {
    s.manual(owner);
    try pool(owner);
    for (stored, 1..) |values, id| {
        var text: [4]u8 = undefined;
        try put(owner, try std.fmt.bufPrint(&text, "{d}", .{id}), &values);
    }
}

fn deadline() i128 {
    return @import("../../platform/time.zig").nanoTimestamp() + 5 * std.time.ns_per_s;
}

fn refused(owner: *Engine, expected: []const u8, pool_id: ?[]const u8, payload: anytype, operation_id: ?[]const u8) !void {
    const body = try s.request("internal.memory.nearest", pool_id, payload, operation_id, false);
    defer t.allocator.free(body);
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expect(reply.value.object.get("result") == null);
    try t.expectEqualStrings(expected, reply.value.object.get("error").?.object.get("code").?.string);
}

test "internal.memory.nearest refuses malformed requests with the layer's error codes" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    try stocked(owner);
    const good = .{ .space_id = "probe", .values = &query };
    try refused(owner, "invalid_request", "a", .{ .embedding = good, .limit = @as(usize, 2), .extra = true }, null);
    try refused(owner, "invalid_request", "a", .{ .embedding = good }, null);
    try refused(owner, "invalid_request", null, .{ .embedding = good, .limit = @as(usize, 2) }, null);
    try refused(owner, "invalid_request", "a", .{ .embedding = good, .limit = @as(usize, 2) }, &try s.id());
    try refused(owner, "invalid_request", "a", .{ .embedding = .{ .space_id = "probe", .values = &[_]f32{ 1, 0 } }, .limit = @as(usize, 2) }, null);
    try refused(owner, "invalid_request", "a", .{ .embedding = .{ .space_id = "other", .values = &query }, .limit = @as(usize, 2) }, null);
    try refused(owner, "invalid_request", "a", .{ .embedding = .{ .space_id = "probe", .values = &[_]f32{ 0, 0, 0 } }, .limit = @as(usize, 2) }, null);
    try refused(owner, "not_found", "b", .{ .embedding = good, .limit = @as(usize, 2) }, null);
    const late = try @import("../protocol/output.zig").encode(t.allocator, .{ .version = @as(u8, 2), .request_id = "late", .operation = "internal.memory.nearest", .pool_id = "a", .payload = .{ .embedding = good, .limit = @as(usize, 2) }, .timeout_ms = @as(u64, 1) }, 1024 * 1024);
    defer t.allocator.free(late);
    const reply = try owner.execute(t.allocator, late, @import("../../platform/time.zig").nanoTimestamp() - 10 * std.time.ns_per_ms);
    defer t.allocator.free(reply.bytes);
    try t.expect(std.mem.indexOf(u8, reply.bytes, "\"code\":\"deadline\"") != null);
    try t.expect(std.mem.indexOf(u8, reply.bytes, "\"hits\"") == null);
}

test "internal.memory.nearest is private and requires an embedding" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try pool(owner);
    try refused(owner, "invalid_request", "a", .{ .query = "text", .limit = @as(usize, 2) }, null);
    const health = try s.request("health.get", null, @import("../protocol/payload.zig").Empty{}, null, false);
    defer t.allocator.free(health);
    const reply = try s.call(owner, health);
    defer reply.deinit();
    const internal = reply.value.object.get("result").?.object.get("internal_capabilities").?.array.items;
    var has_nearest = false;
    for (internal) |name| if (std.mem.eql(u8, name.string, "internal.memory.nearest")) {
        has_nearest = true;
    };
    try t.expect(has_nearest);
    for (reply.value.object.get("result").?.object.get("capabilities").?.array.items) |name| try t.expect(!std.mem.eql(u8, name.string, "internal.memory.nearest"));
}

fn records(owner: *Engine) ![stored.len][]u8 {
    var bodies: [stored.len][]u8 = undefined;
    for (&bodies, 1..) |*body, id| {
        const view = (try s.get(owner.registry, "a", id, deadline())).?;
        defer view.deinit();
        body.* = try view.encode(t.allocator);
    }
    return bodies;
}

test "internal.memory.nearest leaves canonical records, and journal unchanged" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    try stocked(owner);
    _ = try @import("barriers.zig").flush(owner, deadline());
    const before = try records(owner);
    defer for (before) |body| t.allocator.free(body);
    const journal = try owner.journal.stats(deadline());
    const body = try s.request("internal.memory.nearest", "a", .{ .embedding = .{ .space_id = "probe", .values = &query }, .limit = @as(usize, 4), .minimum_score = @as(f64, -1) }, null, false);
    defer t.allocator.free(body);
    for (0..3) |_| {
        const reply = try s.call(owner, body);
        defer reply.deinit();
        try t.expectEqual(@as(usize, 4), reply.value.object.get("result").?.object.get("hits").?.array.items.len);
    }
    _ = try @import("barriers.zig").flush(owner, deadline());
    try t.expectEqualDeep(journal, try owner.journal.stats(deadline()));
    const after = try records(owner);
    defer for (after) |item| t.allocator.free(item);
    for (before, after) |old, new| try t.expectEqualStrings(old, new);
}
