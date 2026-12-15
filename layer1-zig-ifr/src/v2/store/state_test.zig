const std = @import("std");
const t = std.testing;
const Registry = @import("state.zig").Registry;
const s = @import("test_support.zig");

test "explicit IDs and pool isolation survive equal content replacement deletion" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 4);
    try s.createPool(registry, "b", 4);
    try s.put(registry, t.allocator, "a", std.math.maxInt(u64), "🧠\n\"\\", 1);
    try s.put(registry, t.allocator, "a", 2, "🧠\n\"\\", 2);
    try s.put(registry, t.allocator, "b", 2, "other", 3);
    var hits = try registry.search("a", .{ .query = "🧠\n\"\\" }, s.deadline());
    try t.expectEqual(2, hits.count);
    try t.expectEqual(2, hits.hits[0].memory_id);
    try t.expectEqual(std.math.maxInt(u64), hits.hits[1].memory_id);
    try s.remove(registry, "a", 2);
    hits = try registry.search("a", .{ .query = "🧠\n\"\\" }, s.deadline());
    try t.expectEqual(1, hits.count);
    try s.put(registry, t.allocator, "a", std.math.maxInt(u64), "new", 4);
    try t.expectEqual(0, (try registry.search("a", .{ .query = "🧠\n\"\\" }, s.deadline())).count);
    const other = (try s.get(registry, "b", 2, s.deadline())).?;
    defer other.deinit();
    try t.expectEqualStrings("other", other.content());
}

test "full pool rejects new IDs without eviction and allows safe replacement" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 2);
    try s.put(registry, t.allocator, "a", 1, "one", 1);
    try s.put(registry, t.allocator, "a", 2, "two", 2);
    try t.expectError(error.Capacity, s.put(registry, t.allocator, "a", 3, "three", 3));
    try s.put(registry, t.allocator, "a", 1, "updated", 4);
    const survivor = (try s.get(registry, "a", 2, s.deadline())).?;
    defer survivor.deinit();
    try t.expectEqualStrings("two", survivor.content());
    try t.expectEqual(2, (try registry.stats(s.deadline())).records);
    try t.expectError(error.PoolConflict, s.createPool(registry, "a", 3));
    try s.createPool(registry, "a", 2);
    try t.expectEqual(1, (try registry.stats(s.deadline())).pools);
}

test "aborted preparation cannot mutate canonical data before durable admission" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 10);
    try s.put(registry, t.allocator, "a", 1, "original", 1);
    const body = try s.canonical(t.allocator, 1, "must not apply", 2);
    defer t.allocator.free(body);
    var tx = try registry.begin(s.deadline());
    try tx.preparePut("a", body);
    tx.deinit(); // Simulated rejection by admission; no apply callback.
    const view = (try s.get(registry, "a", 1, s.deadline())).?;
    defer view.deinit();
    try t.expectEqualStrings("original", view.content());
    var deletion = try registry.begin(s.deadline());
    try deletion.preparePoolDelete("a");
    deletion.deinit();
    try t.expectEqual(1, (try registry.stats(s.deadline())).records);
}

test "immutable held views retain actual allocation charges after replace and close" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    try s.createPool(registry, "a", 1);
    try s.put(registry, t.allocator, "a", 1, "retained", 1);
    const view = (try s.get(registry, "a", 1, s.deadline())).?;
    const clone = view.clone();
    const before = (try registry.stats(s.deadline())).charged_bytes;
    try s.put(registry, t.allocator, "a", 1, "replaced", 2);
    try t.expect((try registry.stats(s.deadline())).charged_bytes > before);
    const budget = registry.budget;
    registry.deinit();
    try t.expect(budget.used.load(.acquire) > @sizeOf(@import("budget.zig").Budget));
    try t.expectEqualStrings("retained", view.content());
    const encoded = try clone.encode(t.allocator);
    defer t.allocator.free(encoded);
    try t.expect(std.mem.indexOf(u8, encoded, "content_revision\":\"1\"") != null);
    view.deinit();
    try t.expectEqualStrings("retained", clone.content());
    clone.deinit(); // Leak checker also verifies the final account is freed.
}

test "canonical byte budget rejects without losing existing records" {
    const registry = try Registry.create(t.allocator, 48 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 1000);
    var id: u64 = 1;
    while (id < 1000) : (id += 1) {
        s.put(registry, t.allocator, "a", id, "data" ** 256, id) catch |err| {
            try t.expectEqual(error.Capacity, err);
            break;
        };
    }
    try t.expect(id > 1 and id < 1000);
    try t.expectEqual(id - 1, (try registry.stats(s.deadline())).records);
    const view = (try s.get(registry, "a", 1, s.deadline())).?;
    defer view.deinit();
    try t.expectEqualStrings("data" ** 256, view.content());
    try t.expect((try registry.stats(s.deadline())).charged_bytes <= 48 * 1024);
    try t.expect((try registry.stats(s.deadline())).canonical_allocation_denials > 0);
}

test "replacement allocation failures preserve old value and indexes" {
    try t.checkAllAllocationFailures(t.allocator, failedReplacement, .{});
}

fn failedReplacement(a: std.mem.Allocator) !void {
    const registry = try Registry.create(a, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 2);
    try s.put(registry, a, "a", 1, "one", 1);
    try s.put(registry, a, "a", 2, "two", 2);
    s.put(registry, a, "a", 1, "new" ** 1000, 3) catch |err| {
        const view = (try s.get(registry, "a", 1, s.deadline())).?;
        defer view.deinit();
        try t.expectEqualStrings("one", view.content());
        try t.expectEqual(2, (try registry.stats(s.deadline())).records);
        try t.expectEqual(1, (try registry.search("a", .{ .query = "one" }, s.deadline())).count);
        return err;
    };
}
