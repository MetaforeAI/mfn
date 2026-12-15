//! Per-record memory footprint. A stored record must not keep its parsed JSON tree alive:
//! with 384-float embeddings that tree is about 130 KB per record,
//! which capped the whole engine near 8,000 memories at the 1 GiB budget. Other layers charge 3-4 KB.
const std = @import("std");
const t = std.testing;
const Registry = @import("state.zig").Registry;
const Space = @import("../vectors.zig").Space;
const s = @import("test_support.zig");

const dimensions = 384;
const records = 200;
const limit_per_record = 8 * 1024;

fn fill(registry: *Registry, a: std.mem.Allocator, count: usize, first: u64) !void {
    var values: [dimensions]f32 = undefined;
    for (&values, 0..) |*value, index| value.* = @as(f32, @floatFromInt(index + 1)) / 1000.0;
    for (0..count) |n| {
        const id = first + n;
        var content: [64]u8 = undefined;
        const text = try std.fmt.bufPrint(&content, "footprint record number {d} with some ordinary words", .{id});
        const body = try s.canonicalWith(a, id, text, id, "wide", &values);
        defer a.free(body);
        var tx = try registry.begin(s.deadline());
        defer tx.deinit();
        try tx.preparePut("p", body);
        tx.apply();
    }
}

test "a stored record costs under 8 KB, not the parsed JSON tree" {
    const registry = try Registry.create(t.allocator, 1024 * 1024 * 1024);
    defer registry.deinit();
    const wide: Space = .{ .id = "wide", .dimensions = dimensions, .mode = .caller };
    try s.createPoolSpace(registry, "p", 100_000, wide);
    const before = (try registry.stats(s.deadline())).charged_bytes;
    try fill(registry, t.allocator, records, 1);
    const after = try registry.stats(s.deadline());
    const per_record = (after.charged_bytes - before) / records;
    std.debug.print("\nlayer 1 charge per record: {d} bytes ({d} records, {d} dimensions)\n", .{ per_record, after.records, dimensions });
    try t.expect(per_record < limit_per_record);
}

test "charge grows linearly and is released when records are replaced" {
    const registry = try Registry.create(t.allocator, 1024 * 1024 * 1024);
    defer registry.deinit();
    const wide: Space = .{ .id = "wide", .dimensions = dimensions, .mode = .caller };
    try s.createPoolSpace(registry, "p", 100_000, wide);
    try fill(registry, t.allocator, 50, 1);
    const first = (try registry.stats(s.deadline())).charged_bytes;
    try fill(registry, t.allocator, 50, 1); // same ids again: replacements must not accumulate
    const replaced = (try registry.stats(s.deadline())).charged_bytes;
    try t.expect(replaced <= first + first / 20);
}
