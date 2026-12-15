const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");

test "real Zig WAL and LMDB reopen keep full fields and original retry identity" {
    var root = try s.Root.create();
    defer root.deinit();
    const create = try s.request("pool.put", "a", .{ .capacity = @as(usize, 2), .vector_space = .{ .id = "caller", .dimensions = @as(usize, 3), .mode = "caller" } }, &try s.id(), false);
    defer t.allocator.free(create);
    const put = try s.request("memory.put", "a", .{ .memory_id = "18446744073709551615", .content = "literal 🧠\n\"\\", .embedding = .{ .space_id = "caller", .values = [_]f32{ 0.1, -0.0, 1.401298464324817e-45 } }, .tags = [_][]const u8{"kept"}, .metadata = .{ .origin = "test" }, .retention = .{ .pinned = true } }, &try s.id(), false);
    defer t.allocator.free(put);
    const get = try s.request("memory.peek", "a", .{ .memory_id = "18446744073709551615" }, null, false);
    defer t.allocator.free(get);
    const owner = try Engine.open(t.allocator, root.path);
    try s.committed(owner, create);
    try s.committed(owner, put);
    const before = try s.call(owner, get);
    defer before.deinit();
    const checkpoint = try @import("../storage/checkpoint.zig").reconstruct(owner.journal, owner.root, .until_deadline, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    checkpoint.deinit();
    s.stop(owner);
    const recovered = try Engine.open(t.allocator, root.path);
    defer s.stop(recovered);
    try s.committed(recovered, put);
    const after = try s.call(recovered, get);
    defer after.deinit();
    const left = try @import("../protocol/output.zig").encode(t.allocator, before.value, 10 * 1024 * 1024);
    defer t.allocator.free(left);
    const right = try @import("../protocol/output.zig").encode(t.allocator, after.value, 10 * 1024 * 1024);
    defer t.allocator.free(right);
    try t.expectEqualSlices(u8, left, right);
}

test "retained native view prevents clean shutdown and same-path readmission" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    const create = try s.request("pool.put", "a", .{ .vector_space = s.storage_space, .capacity = @as(usize, 1) }, &try s.id(), false);
    defer t.allocator.free(create);
    const put = try s.request("memory.put", "a", .{ .memory_id = "1", .embedding = s.storage_embedding, .content = "retained" }, &try s.id(), false);
    defer t.allocator.free(put);
    try s.committed(owner, create);
    try s.committed(owner, put);
    const held = (try s.get(owner.registry, "a", 1, time.nanoTimestamp() + std.time.ns_per_s)).?;
    try t.expectError(error.OutstandingViews, owner.shutdown(time.nanoTimestamp() + std.time.ns_per_s));
    try t.expectError(error.Busy, owner.destroy());
    try t.expectError(error.Locked, Engine.open(t.allocator, root.path));
    held.deinit();
    s.stop(owner);
    const reopened = try Engine.open(t.allocator, root.path);
    s.stop(reopened);
}

test "stalled writer bounds events without mutating first or claiming clean shutdown" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    const create = try s.request("pool.put", "a", .{ .vector_space = s.storage_space, .capacity = @as(usize, 2000) }, &try s.id(), false);
    defer t.allocator.free(create);
    try s.committed(owner, create);
    owner.journal.disk_mutex.lock();
    var locked = true;
    defer if (locked) owner.journal.disk_mutex.unlock();
    for (1..1025) |number| try accepted(owner, number);
    const counts = try owner.registry.stats(time.nanoTimestamp() + std.time.ns_per_s);
    try t.expectEqual(1024, counts.records);
    const extra = try s.request("memory.put", "a", .{ .memory_id = "2000", .embedding = s.storage_embedding, .content = "must reject" }, &try s.id(), true);
    defer t.allocator.free(extra);
    const denied = try s.call(owner, extra);
    defer denied.deinit();
    try t.expectEqualStrings("overloaded", denied.value.object.get("error").?.object.get("code").?.string);
    try t.expectEqual(1024, (try owner.registry.stats(time.nanoTimestamp() + std.time.ns_per_s)).records);
    try t.expectError(error.Deadline, owner.shutdown(time.nanoTimestamp() + 20 * std.time.ns_per_ms));
    try t.expect(owner.journal.closing.load(.acquire));
    try t.expectError(error.Busy, owner.destroy());
    owner.journal.disk_mutex.unlock();
    locked = false;
}

fn accepted(owner: *Engine, number: usize) !void {
    var number_buffer: [20]u8 = undefined;
    const body = try s.request("memory.put", "a", .{ .memory_id = try std.fmt.bufPrint(&number_buffer, "{d}", .{number}), .embedding = s.storage_embedding, .content = "queued" }, &try s.id(), true);
    defer t.allocator.free(body);
    const response = try s.call(owner, body);
    defer response.deinit();
    try t.expectEqualStrings("accepted", response.value.object.get("status").?.string);
}
