const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const time = @import("../../platform/time.zig");
const Engine = @import("engine.zig").Engine;
fn deadline() i128 {
    return time.nanoTimestamp() + 5 * std.time.ns_per_s;
}

fn receipt(owner: *Engine, body: []const u8) !u64 {
    const value = try s.call(owner, body);
    defer value.deinit();
    try t.expectEqualStrings("committed", value.value.object.get("status").?.string);
    const items = value.value.object.get("receipts").?.array.items;
    try t.expectEqual(1, items.len);
    const sequence = items[0].object.get("sequence").?;
    return @import("../protocol/json.zig").typed(u64, value.arena.allocator(), sequence);
}

test "absent pool deletion journals real no-op and retry never deletes later replacement" {
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    s.manual(owned.value.?);
    const body = try s.request("memory.delete", "a", .{ .memory_id = "1" }, &try s.id(), false);
    defer t.allocator.free(body);
    const first = try receipt(owned.value.?, body);
    try t.expectEqual(0, (try owned.value.?.registry.stats(deadline())).pools);
    const snapshot = try @import("snapshots.zig").create(owned.value.?, deadline());
    snapshot.deinit();
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try t.expectEqual(0, (try owned.value.?.registry.stats(deadline())).pools);
    try t.expectEqual(first, try receipt(owned.value.?, body));
    try s.fixture(owned.value.?, "later replacement", .{});
    try t.expectEqual(first, try receipt(owned.value.?, body));
    try replacement(owned.value.?);
    const missing = try s.request("memory.delete", "a", .{ .memory_id = "99" }, &try s.id(), false);
    defer t.allocator.free(missing);
    _ = try receipt(owned.value.?, missing);
    owned.close();
    owned = try s.Owned.open(root.path);
    try replacement(owned.value.?);
}

fn replacement(owner: *Engine) !void {
    const node = (try s.get(owner.registry, "a", 1, deadline())).?;
    defer node.deinit();
    try t.expectEqualStrings("later replacement", node.content());
}

test "private inspection sees expired memory without reinforcement and expiry retries complete" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.fixture(owner, "expired", .{ .expires_at_us = @as(u64, 1) });
    const inspect = try s.request("internal.memory.inspect", "a", .{ .memory_id = "1" }, null, false);
    defer t.allocator.free(inspect);
    const observed = try s.call(owner, inspect);
    defer observed.deinit();
    try t.expectEqualStrings("ok", observed.value.object.get("status").?.string);
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const candidate = try s.expiryGuard(owner, arena.allocator(), 1, deadline());
    const expire = try s.request("internal.memory.expire", "a", .{ .candidate = candidate }, &try s.id(), false);
    defer t.allocator.free(expire);
    const first = try receipt(owner, expire);
    try t.expectEqual(first, try receipt(owner, expire));
    const absent = try s.call(owner, inspect);
    defer absent.deinit();
    try t.expectEqualStrings("not_found", absent.value.object.get("error").?.object.get("code").?.string);
    try t.expect((try s.get(owner.registry, "a", 1, deadline())) == null);
}

test "private expiry rejects foreign provenance and stale guard without deleting replacement" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.fixture(owner, "expired", .{ .expires_at_us = @as(u64, 1) });
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    var candidate = try s.expiryGuard(owner, arena.allocator(), 1, deadline());
    candidate.provenance.layer = 2;
    try rejected(owner, candidate, "invalid_request");
    candidate.provenance.layer = 1;
    try s.replace(owner, "replacement", .{});
    try rejected(owner, candidate, "stale");
    const retained = (try s.get(owner.registry, "a", 1, deadline())).?;
    defer retained.deinit();
    try t.expectEqualStrings("replacement", retained.content());
}

fn rejected(owner: *Engine, candidate: anytype, code: []const u8) !void {
    const body = try s.request("internal.memory.expire", "a", .{ .candidate = candidate }, &try s.id(), false);
    defer t.allocator.free(body);
    const value = try s.call(owner, body);
    defer value.deinit();
    try t.expectEqualStrings("error", value.value.object.get("status").?.string);
    try t.expectEqualStrings(code, value.value.object.get("error").?.object.get("code").?.string);
}
