const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const uuid = @import("../storage/uuid.zig");
const time = @import("../../platform/time.zig");
comptime {
    _ = @import("private_lifecycle_test.zig");
}
fn deadline() i128 {
    return time.nanoTimestamp() + 5 * std.time.ns_per_s;
}

test "expiry hides expired reads but retains capacity until authenticated commitment" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.fixture(owner, "eligible", .{ .expires_at_us = @as(u64, 1) });
    try t.expectError(error.MemoryNotFound, @import("access.zig").peek(owner, "a", 1, 2, deadline()));
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const candidate = try s.expiryGuard(owner, arena.allocator(), 1, deadline());
    try t.expectEqual(.not_due, try owner.admitExpiry(candidate, try uuid.operation(), 0, deadline()));
    const held = (try s.get(owner.registry, "a", 1, deadline())).?;
    owner.journal.disk_mutex.lock();
    var locked = true;
    defer if (locked) owner.journal.disk_mutex.unlock();
    const ticket = (try owner.admitExpiry(candidate, try uuid.operation(), 2, deadline())).admitted;
    const charged = owner.registry.budget.used.load(.acquire);
    try t.expect(!try owner.completeExpiry(ticket, deadline()));
    try t.expectEqual(1, (try owner.registry.stats(deadline())).records);
    try t.expectEqual(charged, owner.registry.budget.used.load(.acquire));
    owner.journal.disk_mutex.unlock();
    locked = false;
    _ = try owner.journal.flush(deadline());
    var forged = ticket;
    forged.receipt.sequence += 1;
    try t.expect(!try owner.completeExpiry(forged, deadline()));
    try t.expect(try owner.completeExpiry(ticket, deadline()));
    try t.expectEqual(0, (try owner.registry.stats(deadline())).records);
    try t.expectEqualStrings("eligible", held.content());
    held.deinit();
    try t.expect(owner.registry.budget.used.load(.acquire) < charged);
}

test "committed expiry cannot delete a replacement and checkpoint replay cannot resurrect" {
    var root = try s.Root.create();
    defer root.deinit();
    var handle = try s.Owned.open(root.path);
    defer handle.close();
    const owner = handle.value.?;
    s.manual(owner);
    try s.fixture(owner, "old", .{ .expires_at_us = @as(u64, 1) });
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const candidate = try s.expiryGuard(owner, arena.allocator(), 1, deadline());
    const ticket = (try owner.admitExpiry(candidate, try uuid.operation(), 2, deadline())).admitted;
    _ = try owner.journal.flush(deadline());
    try s.replace(owner, "replacement", .{});
    try t.expect(!try owner.completeExpiry(ticket, deadline()));
    try t.expectEqual(.stale, try owner.admitExpiry(candidate, try uuid.operation(), 2, deadline()));
    const root_snapshot = try @import("snapshots.zig").create(owner, deadline());
    root_snapshot.deinit();
    handle.close();
    handle = try s.Owned.open(root.path);
    const reopened = handle.value.?;
    s.manual(reopened);
    const value = (try s.get(reopened.registry, "a", 1, deadline())).?;
    try t.expectEqualStrings("replacement", value.content());
    value.deinit();
    try s.replace(reopened, "expire after checkpoint", .{ .expires_at_us = @as(u64, 1) });
    _ = try reopened.admitExpiry(try s.expiryGuard(reopened, arena.allocator(), 1, deadline()), try uuid.operation(), 2, deadline());
    _ = try reopened.journal.flush(deadline());
    handle.close(); // Simulates lost completion ticket: committed WAL replay must still delete.
    handle = try s.Owned.open(root.path);
    const recovered = handle.value.?;
    try t.expect((try s.get(recovered.registry, "a", 1, deadline())) == null);
}

test "pinned records refuse expiry and cold exact matches remain available" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.fixture(owner, "cold", .{ .pinned = true });
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const guard = try s.expiryGuard(owner, arena.allocator(), 1, deadline());
    try t.expectEqual(.stale, try owner.admitExpiry(guard, try uuid.operation(), 2, deadline()));
    const now = time.micros() + 40 * @as(u64, 604_800_000_000);
    const matches = try @import("../store/search.zig").at(owner.registry, "a", .{ .query = "cold" }, deadline(), now);
    try t.expectEqual(1, matches.count);
    try t.expect(matches.hits[0].activation < 0.000001);
    _ = try @import("barriers.zig").flush(owner, deadline());
    const read = (try s.get(owner.registry, "a", 1, deadline())).?;
    defer read.deinit();
    try t.expectEqual(0, read.snapshot().access_count);
}
