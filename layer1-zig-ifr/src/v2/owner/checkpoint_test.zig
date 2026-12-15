//! Deterministic real writer exclusion, not a fake storage backend.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");
const view = @import("../storage/view.zig");

test "LMDB reconstruction excludes an admitted but unsynchronized hot record" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    const create = try s.request("pool.put", "a", .{ .vector_space = s.storage_space, .capacity = @as(usize, 2) }, &try s.id(), false);
    defer t.allocator.free(create);
    try s.committed(owner, create);
    owner.journal.disk_mutex.lock();
    defer owner.journal.disk_mutex.unlock();
    const put = try s.request("memory.put", "a", .{ .memory_id = "1", .embedding = s.storage_embedding, .content = "not synchronized" }, &try s.id(), true);
    defer t.allocator.free(put);
    const reply = try s.call(owner, put);
    defer reply.deinit();
    try t.expectEqualStrings("accepted", reply.value.object.get("status").?.string);
    try t.expectEqual(1, (try owner.registry.stats(time.nanoTimestamp() + std.time.ns_per_s)).records);
    try owner.journal.disk.seal(); // Captures committed sequence 1 while the real writer is blocked.
    const source = try view.View.open(t.allocator, owner.journal.disk.dir, owner.journal.disk.root.value.body);
    defer source.close();
    const snapshot = try @import("../storage/builder.zig").build(owner.journal, source, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    defer @import("../storage/builder.zig").freeSnapshot(t.allocator, snapshot);
    defer @import("../storage/candidate.zig").remove(owner.journal.disk.dir, snapshot.file.path);
    try t.expectEqual(1, snapshot.covered_sequence);
    try absentInCheckpoint(owner, snapshot);
}

fn absentInCheckpoint(owner: *Engine, snapshot: @import("../storage/manifest.zig").Snapshot) !void {
    var body = owner.journal.disk.root.value.body;
    body.snapshot = snapshot;
    body.sealed_segments = &.{};
    const source = try view.View.open(t.allocator, owner.journal.disk.dir, body);
    defer source.close();
    const reader = try @import("../storage/reader.zig").Reader.open(t.allocator, source);
    defer reader.close();
    var tx = try @import("../storage/lmdb.zig").Transaction.begin(&reader.env, true);
    defer tx.abort();
    var buffer: [128]u8 = undefined;
    const key = try @import("effect.zig").memoryKey(&buffer, "a", 1);
    try t.expect(try tx.get(reader.env.canonical, key) == null);
    try t.expect(try tx.get(reader.env.canonical, "\x00a") != null);
}

test "64 MiB admitted plus in-flight bytes reject before canonical apply" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    const create = try s.request("pool.put", "a", .{ .vector_space = s.storage_space, .capacity = @as(usize, 64) }, &try s.id(), false);
    defer t.allocator.free(create);
    try s.committed(owner, create);
    owner.journal.disk_mutex.lock();
    defer owner.journal.disk_mutex.unlock();
    // Random letters: each stored frame is the compressed content, a little over half its size.
    const content = try t.allocator.alloc(u8, 9 * 1024 * 1024);
    defer t.allocator.free(content);
    var prng = std.Random.DefaultPrng.init(3);
    for (content) |*byte| byte.* = 'a' + prng.random().uintLessThan(u8, 26);
    var accepted: u64 = 0;
    var frame: usize = 0;
    while (true) : (accepted += 1) {
        const queued = (try owner.journal.stats(time.nanoTimestamp() + std.time.ns_per_s)).queued_bytes;
        if (!try largeAccepted(owner, content, accepted + 1)) break;
        frame = (try owner.journal.stats(time.nanoTimestamp() + std.time.ns_per_s)).queued_bytes - queued;
    }
    try t.expect(accepted >= 2 and frame < content.len);
    try t.expectEqual(accepted, (try owner.registry.stats(time.nanoTimestamp() + std.time.ns_per_s)).records);
    const stats = try owner.journal.stats(time.nanoTimestamp() + std.time.ns_per_s);
    try t.expectEqual(accepted, stats.queued_events);
    try t.expect(stats.queued_bytes <= 64 * 1024 * 1024 and stats.queued_bytes + frame > 64 * 1024 * 1024);
}

/// True when the put was accepted; false when it was refused as overloaded.
fn largeAccepted(owner: *Engine, content: []const u8, number: u64) !bool {
    var number_buffer: [20]u8 = undefined;
    const put = try s.request("memory.put", "a", .{ .memory_id = try std.fmt.bufPrint(&number_buffer, "{d}", .{number}), .embedding = s.storage_embedding, .content = content }, &try s.id(), true);
    defer t.allocator.free(put);
    const reply = try s.call(owner, put);
    defer reply.deinit();
    const status = reply.value.object.get("status").?.string;
    if (std.mem.eql(u8, status, "accepted")) return true;
    try t.expectEqualStrings("error", status);
    try t.expectEqualStrings("overloaded", reply.value.object.get("error").?.object.get("code").?.string);
    return false;
}
