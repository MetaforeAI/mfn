const std = @import("std");
const t = std.testing;
const Registry = @import("state.zig").Registry;
const s = @import("test_support.zig");
const time = @import("../../platform/time.zig");
const Worker = struct { registry: *Registry, start: u64, failed: *std.atomic.Value(bool) };

test "concurrent writers reads deletes and exact-index counters stay coherent" {
    const registry = try Registry.create(t.allocator, 8 * 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 500);
    var failed: std.atomic.Value(bool) = .init(false);
    var threads: [4]std.Thread = undefined;
    for (&threads, 0..) |*thread, id| thread.* = try std.Thread.spawn(.{}, run, .{Worker{
        .registry = registry,
        .start = @as(u64, @intCast(id)) * 100 + 1,
        .failed = &failed,
    }});
    for (threads) |thread| thread.join();
    try t.expect(!failed.load(.acquire));
    const stats = try registry.stats(s.deadline());
    try t.expectEqual(200, stats.records);
    try t.expectEqual(400, stats.gets);
    try t.expectEqual(400, stats.searches);
    const result = try registry.search("a", .{ .query = "same", .top_k = 100 }, s.deadline());
    try t.expectEqual(100, result.count);
    for (result.hits[0..result.count], 0..) |hit, index| {
        if (index > 0) try t.expect(result.hits[index - 1].memory_id < hit.memory_id);
    }
}

fn run(worker: Worker) void {
    exercise(worker) catch worker.failed.store(true, .release);
}

fn exercise(worker: Worker) !void {
    for (worker.start..worker.start + 100) |id| {
        try s.put(worker.registry, t.allocator, "a", id, "same", id);
        const view = (try s.get(worker.registry, "a", id, s.deadline())).?;
        defer view.deinit();
        try t.expectEqualStrings("same", view.content());
        const hits = try worker.registry.search("a", .{ .query = "same", .top_k = 1 }, s.deadline());
        try t.expectEqual(1, hits.count);
        if (id % 2 == 0) try s.remove(worker.registry, "a", id);
    }
}

test "contention uses caller deadline and prepared apply is infallible after it" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 1);
    const body = try s.canonical(t.allocator, 1, "admitted", 1);
    defer t.allocator.free(body);
    var tx = try registry.begin(time.nanoTimestamp() + 20 * std.time.ns_per_ms);
    try tx.preparePut("a", body);
    var timed_out: std.atomic.Value(bool) = .init(false);
    const reader = try std.Thread.spawn(.{}, blockedRead, .{ registry, &timed_out });
    reader.join(); // Writer intentionally holds the gate beyond reader deadline.
    try t.expect(timed_out.load(.acquire));
    time.sleep(20 * std.time.ns_per_ms);
    tx.apply(); // Future WAL admission already owns it; no deadline cancellation.
    tx.deinit();
    const view = (try s.get(registry, "a", 1, s.deadline())).?;
    defer view.deinit();
    try t.expectEqualStrings("admitted", view.content());
}

fn blockedRead(registry: *Registry, timed_out: *std.atomic.Value(bool)) void {
    const result = s.get(registry, "a", 1, time.nanoTimestamp() + 10 * std.time.ns_per_ms);
    if (result) |view| {
        if (view) |value| value.deinit();
    } else |err| timed_out.store(err == error.Deadline, .release);
}
