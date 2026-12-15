const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");

test "scheduled reconstruction closing normally is not a fatal scheduler failure" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    owner.journal.disk_mutex.lock();
    var locked = true;
    defer if (locked) owner.journal.disk_mutex.unlock();
    // Controlled threshold fixture, not an assertion of 256 MiB written or elapsed pilot time.
    owner.journal.disk.unsnapshotted_bytes.store(256 * 1024 * 1024, .release);
    const deadline = time.nanoTimestamp() + std.time.ns_per_s;
    while (owner.snapshot_requests.load(.acquire) == 0) {
        try time.check(deadline);
        time.sleep(100_000);
    }
    // If closure wins before capture's lock wait it can finish immediately;
    // otherwise the held real disk gate must yield a bounded, non-clean deadline.
    owner.shutdown(time.nanoTimestamp() + 20 * std.time.ns_per_ms) catch |err| {
        try t.expectEqual(error.Deadline, err);
        try t.expectError(error.Busy, owner.destroy());
    };
    owner.journal.disk_mutex.unlock();
    locked = false;
    try owner.shutdown(time.nanoTimestamp() + std.time.ns_per_s);
    try t.expect(!owner.scheduler_failed.load(.acquire));
    try t.expectEqual(0, owner.snapshot_failures.load(.acquire));
    try t.expectEqual(0, owner.snapshot_requests.load(.acquire));
}

test "receipt pressure and expired admission deadlines never mutate first" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    const create = try s.request("pool.put", "a", .{ .vector_space = s.storage_space, .capacity = @as(usize, 2) }, &try s.id(), false);
    defer t.allocator.free(create);
    try s.committed(owner, create);
    owner.journal.ledger.maximum = 1; // Controlled ledger bound, production remains one million.
    const put = try s.request("memory.put", "a", .{ .memory_id = "1", .embedding = s.storage_embedding, .content = "reject" }, &try s.id(), true);
    defer t.allocator.free(put);
    const rejected = try s.call(owner, put);
    defer rejected.deinit();
    try t.expectEqualStrings("capacity", rejected.value.object.get("error").?.object.get("code").?.string);
    owner.journal.ledger.maximum = 1_000_000;
    try contentionDeadline(owner);
    try t.expectEqual(0, (try owner.registry.stats(time.nanoTimestamp() + std.time.ns_per_s)).records);
    try t.expectEqual(1, (try owner.journal.stats(time.nanoTimestamp() + std.time.ns_per_s)).committed_sequence);
}

fn contentionDeadline(owner: *Engine) !void {
    const body = try @import("../protocol/output.zig").encode(t.allocator, .{ .version = @as(u8, 2), .request_id = "expired-lock", .operation = "memory.put", .pool_id = "a", .operation_id = &try s.id(), .timeout_ms = @as(u64, 1), .payload = .{ .memory_id = "1", .embedding = s.storage_embedding, .content = "must not admit" } }, 4096);
    defer t.allocator.free(body);
    owner.gate.lock();
    defer owner.gate.unlock();
    const rejected = try s.call(owner, body);
    defer rejected.deinit();
    try t.expectEqualStrings("deadline", rejected.value.object.get("error").?.object.get("code").?.string);
    try t.expect(rejected.value.object.get("receipts") == null);
}

test "idle store with zero unsnapshotted bytes never triggers periodic checkpoints" {
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    const owner = owned.value.?;
    owner.last_checkpoint_ns.store(0, .release);
    time.sleep(50 * std.time.ns_per_ms);
    try t.expectEqual(@as(u64, 0), owner.snapshot_successes.load(.acquire));
    try t.expectEqual(@as(usize, 0), owner.snapshot_requests.load(.acquire));
    try s.fixture(owner, "idle-check", .{});
    const snap = try @import("snapshots.zig").create(owner, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned = try s.Owned.open(root.path);
    const reopened = owned.value.?;
    try t.expectEqual(@as(u64, 0), reopened.journal.disk.unsnapshotted_bytes.load(.acquire));
    reopened.last_checkpoint_ns.store(0, .release);
    time.sleep(50 * std.time.ns_per_ms);
    try t.expectEqual(@as(u64, 0), reopened.snapshot_successes.load(.acquire));
}
