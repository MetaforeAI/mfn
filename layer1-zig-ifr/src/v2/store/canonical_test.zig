const std = @import("std");
const t = std.testing;
const Registry = @import("state.zig").Registry;
const Node = @import("node.zig").Node;
const Budget = @import("budget.zig").Budget;
const s = @import("test_support.zig");
const json = @import("../protocol/json.zig");

test "canonical records reject foreign origins missing defaults and invalid vectors" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 10);
    const body = try s.canonical(t.allocator, 1, "one", 1);
    defer t.allocator.free(body);
    const parsed = try json.parse(t.allocator, body);
    defer parsed.deinit();
    const a = parsed.arena.allocator();
    var memory = parsed.value.object.getPtr("memory").?;
    try memory.object.getPtr("embedding").?.object.put(a, "values", .{ .array = std.array_list.Managed(std.json.Value).init(a) });
    try rejectCanonical(registry, parsed.value);
    memory.object.getPtr("embedding").?.object.getPtr("values").?.array.append(.{ .number_string = "1" }) catch unreachable;
    try rejectCanonical(registry, parsed.value); // Dimension mismatch, not zero.
    _ = memory.object.swapRemove("retention");
    try rejectCanonical(registry, parsed.value);
    var fresh = try json.parse(t.allocator, body);
    defer fresh.deinit();
    try fresh.value.object.getPtr("provenance").?.object.put(fresh.arena.allocator(), "layer", .{ .number_string = "2" });
    try rejectCanonical(registry, fresh.value);
    _ = fresh.value.object.swapRemove("format_version");
    try rejectCanonical(registry, fresh.value);
    try t.expectEqual(0, (try registry.stats(s.deadline())).records);
}

fn rejectCanonical(registry: *Registry, value: std.json.Value) !void {
    const bytes = try std.json.Stringify.valueAlloc(t.allocator, value, .{});
    defer t.allocator.free(bytes);
    var tx = try registry.begin(s.deadline());
    defer tx.deinit();
    if (tx.preparePut("a", bytes)) |_| return error.InvalidCanonicalAccepted else |_| {}
}

test "colliding content buckets compare exact bytes and unlink every position" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "a", 10);
    try s.put(registry, t.allocator, "a", 1, "one", 1);
    const hash = @import("../../kernel/hash.zig").murmurHash3(0x12345678)("one");
    for (2..5) |id| try forcedCollision(registry, id, hash);
    var hits = try registry.search("a", .{ .query = "one" }, s.deadline());
    try t.expectEqual(1, hits.count); // Same full hash is NOT identity/equality.
    try s.remove(registry, "a", 3); // Middle of collision list.
    try s.remove(registry, "a", 4); // Head.
    hits = try registry.search("a", .{ .query = "one" }, s.deadline());
    try t.expectEqual(1, hits.count);
    try s.remove(registry, "a", 1); // Tail; remaining ID is still addressable.
    const survivor = (try s.get(registry, "a", 2, s.deadline())).?;
    defer survivor.deinit();
    try t.expectEqualStrings("different", survivor.content());
}

fn forcedCollision(registry: *Registry, id: u64, hash: u64) !void {
    const bytes = try s.canonical(t.allocator, id, "different", id);
    defer t.allocator.free(bytes);
    var tx = try registry.begin(s.deadline());
    defer tx.deinit();
    try tx.preparePut("a", bytes);
    tx.change.?.put.node.content_hash = hash; // Explicit fault injection only.
    try tx.change.?.put.pool.contents.ensureUnusedCapacity(registry.budget.allocator(), 1);
    tx.apply();
}

test "allocation budget rolls back refused growth and accounts shrink/free" {
    const budget = try Budget.create(t.allocator, 1024);
    defer budget.release();
    const a = budget.allocator();
    const bytes = try a.alloc(u8, 100);
    const initial = budget.used.load(.acquire);
    try t.expect(initial >= 100);
    try t.expectError(error.OutOfMemory, a.realloc(bytes, 2048));
    try t.expectEqual(initial, budget.used.load(.acquire));
    const shrunk = try a.realloc(bytes, 20);
    try t.expectEqual(initial - 80, budget.used.load(.acquire));
    a.free(shrunk);
    try t.expectEqual(@sizeOf(Budget), budget.used.load(.acquire));
}

test "allocation denials are attempts not mutation counts or stale OOM evidence" {
    var parent = std.testing.FailingAllocator.init(t.allocator, .{});
    const budget = try Budget.create(parent.allocator(), 1024);
    defer budget.release();
    budget.allocation_denials.store(std.math.maxInt(u64), .release);
    try t.expectError(error.OutOfMemory, budget.allocator().alloc(u8, 2048));
    try t.expectEqual(error.Capacity, budget.classify(error.OutOfMemory));
    try t.expectEqual(std.math.maxInt(u64), budget.allocation_denials.load(.acquire));
    parent.fail_index = parent.alloc_index;
    try t.expectError(error.OutOfMemory, budget.allocator().alloc(u8, 8));
    try t.expectEqual(error.OutOfMemory, budget.classify(error.OutOfMemory));
}
