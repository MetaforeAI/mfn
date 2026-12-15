const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");
const output = @import("../protocol/output.zig");

fn deadline() i128 {
    return time.nanoTimestamp() + 5 * std.time.ns_per_s;
}

const Access = struct { access_count: u64, last_accessed_at_us: u64, activation: f64, updated_at_us: u64 };

fn access(owner: *Engine) !Access {
    const view = (try s.get(owner.registry, "a", 1, deadline())).?;
    defer view.deinit();
    const record = view.snapshot();
    return .{ .access_count = record.access_count, .last_accessed_at_us = record.last_accessed_at_us, .activation = record.attention.activation, .updated_at_us = record.attention.updated_at_us };
}

fn result(owner: *Engine, body: []const u8) ![]u8 {
    const reply = try s.call(owner, body);
    defer reply.deinit();
    return output.encode(t.allocator, reply.value.object.get("result").?, 10 * 1024 * 1024);
}

test "memory.peek is unobserved and leaves the record unchanged" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.fixture(owner, "peeked", .{});
    const before = try access(owner);
    const peek = try s.request("memory.peek", "a", .{ .memory_id = "1" }, null, false);
    defer t.allocator.free(peek);
    const peeked = try result(owner, peek);
    defer t.allocator.free(peeked);
    try t.expect(std.mem.indexOf(u8, peeked, "\"telemetry\":\"unobserved\"") != null);
    const read = try @import("../protocol/json.zig").parse(t.allocator, peeked);
    defer read.deinit();
    const durability = read.value.object.get("durability").?.object;
    try t.expectEqualStrings("committed", durability.get("content").?.string);
    try t.expectEqualStrings("committed", durability.get("telemetry").?.string);
    for (0..2) |_| {
        const again = try result(owner, peek);
        defer t.allocator.free(again);
        try t.expectEqualStrings(peeked, again);
    }
    _ = try @import("barriers.zig").flush(owner, deadline());
    try t.expectEqualDeep(before, try access(owner));
}

test "internal.memory.search finds exact matches as unobserved and never queues a touch" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.fixture(owner, "peeked", .{});
    const before = try access(owner);
    const quiet = try s.request("internal.memory.search", "a", .{ .query = "peeked" }, null, false);
    defer t.allocator.free(quiet);
    const found = try result(owner, quiet);
    defer t.allocator.free(found);
    try t.expect(std.mem.indexOf(u8, found, "\"memory_id\":\"1\"") != null);
    try t.expect(std.mem.indexOf(u8, found, "\"telemetry\":\"unobserved\"") != null);
    _ = try @import("barriers.zig").flush(owner, deadline());
    try t.expectEqualDeep(before, try access(owner));
    const retired = try s.request("memory.search", "a", .{ .query = "peeked" }, null, false);
    defer t.allocator.free(retired);
    const rejected = try s.call(owner, retired);
    defer rejected.deinit();
    try t.expectEqualStrings("invalid_request", rejected.value.object.get("error").?.object.get("code").?.string);
}

test "memory.peek misses expired and absent records" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.fixture(owner, "expired", .{ .expires_at_us = @as(u64, 1) });
    for ([_][]const u8{ "1", "2" }) |memory_id| {
        const body = try s.request("memory.peek", "a", .{ .memory_id = memory_id }, null, false);
        defer t.allocator.free(body);
        const reply = try s.call(owner, body);
        defer reply.deinit();
        try t.expectEqualStrings("not_found", reply.value.object.get("error").?.object.get("code").?.string);
    }
}
