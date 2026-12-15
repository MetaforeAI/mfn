//! Store-level recall by pattern: brute-force reference, refusals, exclusions, ties, deadline.
const std = @import("std");
const t = std.testing;
const Registry = @import("state.zig").Registry;
const Nearest = @import("../protocol/private.zig").Nearest;
const Retention = @import("../record.zig").Retention;
const scan = @import("nearest.zig").scan;
const s = @import("test_support.zig");

const dimensions = 768;
const records = 300;
const plain: Retention = .{ .pinned = false, .expires_at_us = null };

const Fixture = struct {
    registry: *Registry,
    vectors: [][dimensions]f32,
    fn create(count: usize, seed: u64) !Fixture {
        const registry = try Registry.create(t.allocator, 1024 * 1024 * 1024);
        errdefer registry.deinit();
        try s.createPoolSpace(registry, "p", 100_000, .{ .id = "wide", .dimensions = dimensions, .mode = .caller });
        const vectors = try t.allocator.alloc([dimensions]f32, count);
        errdefer t.allocator.free(vectors);
        var prng = std.Random.DefaultPrng.init(seed);
        for (vectors, 1..) |*values, id| {
            fill(prng.random(), values);
            try store(registry, "wide", id, values, plain);
        }
        return .{ .registry = registry, .vectors = vectors };
    }
    fn deinit(self: Fixture) void {
        t.allocator.free(self.vectors);
        self.registry.deinit();
    }
};

fn fill(random: std.Random, values: []f32) void {
    for (values) |*value| value.* = random.float(f32) * 2 - 1;
}

fn store(registry: *Registry, space_id: []const u8, id: u64, values: []const f32, retention: Retention) !void {
    var content: [32]u8 = undefined;
    const text = try std.fmt.bufPrint(&content, "record {d}", .{id});
    const body = try s.canonicalRetained(t.allocator, id, text, id, space_id, values, retention);
    defer t.allocator.free(body);
    var tx = try registry.begin(s.deadline());
    defer tx.deinit();
    try tx.preparePut("p", body);
    tx.apply();
}

fn ask(space_id: []const u8, values: []const f32, limit: usize, minimum: f64) Nearest {
    return .{ .embedding = .{ .space_id = space_id, .values = values }, .limit = limit, .minimum_score = minimum };
}

const Expected = struct { id: u64, score: f64 };

fn descending(_: void, a: Expected, b: Expected) bool {
    return a.score > b.score or (a.score == b.score and a.id < b.id);
}

/// Naive sequential f64 cosine over every stored vector, sorted by score then id.
fn reference(vectors: []const [dimensions]f32, query: []const f32) ![]Expected {
    const expected = try t.allocator.alloc(Expected, vectors.len);
    for (vectors, expected, 1..) |values, *entry, id| {
        var dot: f64 = 0;
        var left: f64 = 0;
        var right: f64 = 0;
        for (query, values) |x, y| {
            dot += @as(f64, x) * y;
            left += @as(f64, x) * x;
            right += @as(f64, y) * y;
        }
        entry.* = .{ .id = id, .score = dot / (@sqrt(left) * @sqrt(right)) };
    }
    std.mem.sort(Expected, expected, {}, descending);
    return expected;
}

fn expectReference(fixture: Fixture, query: []const f32, limit: usize, minimum: f64) !void {
    const expected = try reference(fixture.vectors, query);
    defer t.allocator.free(expected);
    var eligible: usize = 0;
    while (eligible < expected.len and expected[eligible].score >= minimum) eligible += 1;
    const found = try fixture.registry.nearest("p", ask("wide", query, limit, minimum), s.deadline());
    try t.expectEqual(@min(limit, eligible), found.count);
    try t.expectEqual(@as(usize, records), found.records_examined);
    for (found.hits[0..found.count], expected[0..found.count]) |hit, want| {
        try t.expectEqual(want.id, hit.memory_id);
        try t.expectApproxEqAbs(want.score, hit.score, 1e-12);
    }
}

test "nearest equals a brute-force cosine reference over 300 seeded 768-dimension vectors" {
    const fixture = try Fixture.create(records, 0x5eed);
    defer fixture.deinit();
    var prng = std.Random.DefaultPrng.init(0xfeed);
    var query: [dimensions]f32 = undefined;
    for (0..3) |_| {
        fill(prng.random(), &query);
        try expectReference(fixture, &query, 100, -1);
        try expectReference(fixture, &query, 7, -1);
        try expectReference(fixture, &query, 100, 0.05);
    }
    const own = try fixture.registry.nearest("p", ask("wide", &fixture.vectors[41], 1, 0), s.deadline());
    try t.expectEqual(@as(u64, 42), own.hits[0].memory_id);
    try t.expectApproxEqAbs(@as(f64, 1), own.hits[0].score, 1e-12);
}

test "nearest refuses a query outside the pool's vector space" {
    const fixture = try Fixture.create(4, 1);
    defer fixture.deinit();
    var query: [dimensions + 1]f32 = @splat(0.5);
    const r = fixture.registry;
    try t.expectError(error.InvalidVector, r.nearest("p", ask("wide", query[0 .. dimensions - 1], 3, 0), s.deadline()));
    try t.expectError(error.InvalidVector, r.nearest("p", ask("wide", &query, 3, 0), s.deadline()));
    try t.expectError(error.InvalidVector, r.nearest("p", ask("other", query[0..dimensions], 3, 0), s.deadline()));
    try t.expectError(error.PoolNotFound, r.nearest("q", ask("wide", query[0..dimensions], 3, 0), s.deadline()));
    try t.expectError(error.InvalidLimit, r.nearest("p", ask("wide", query[0..dimensions], 0, 0), s.deadline()));
    try t.expectError(error.InvalidLimit, r.nearest("p", ask("wide", query[0..dimensions], 101, 0), s.deadline()));
    try t.expectError(error.InvalidSearch, r.nearest("p", ask("wide", query[0..dimensions], 3, 1.5), s.deadline()));
    try t.expectError(error.InvalidSearch, r.nearest("p", ask("wide", query[0..dimensions], 3, std.math.nan(f64)), s.deadline()));
    for ([_]f32{ std.math.nan(f32), std.math.inf(f32) }) |bad| {
        query[3] = bad;
        try t.expectError(error.InvalidVector, r.nearest("p", ask("wide", query[0..dimensions], 3, 0), s.deadline()));
    }
    @memset(&query, 0);
    try t.expectError(error.InvalidVector, r.nearest("p", ask("wide", query[0..dimensions], 3, 0), s.deadline()));
}

test "an empty pool answers no hits after examining nothing" {
    const fixture = try Fixture.create(0, 1);
    defer fixture.deinit();
    const query: [dimensions]f32 = @splat(1);
    const found = try fixture.registry.nearest("p", ask("wide", &query, 5, -1), s.deadline());
    try t.expectEqual(@as(usize, 0), found.count);
    try t.expectEqual(@as(usize, 0), found.records_examined);
}

fn ids(registry: *Registry, minimum: f64) ![8]u64 {
    const found = try registry.nearest("p", ask("fixture", &.{ 2, 0 }, 8, minimum), s.deadline());
    var result: [8]u64 = @splat(0);
    for (found.hits[0..found.count], 0..) |hit, index| result[index] = hit.memory_id;
    try t.expectEqual(@as(usize, 6), found.records_examined);
    return result;
}

test "nearest skips expired and deleted records and breaks ties by salience then id" {
    const registry = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "p", 16);
    try store(registry, "fixture", 1, &.{ 1, 0 }, .{ .pinned = false, .expires_at_us = 1 });
    try store(registry, "fixture", 5, &.{ 1, 0 }, plain);
    try store(registry, "fixture", 2, &.{ 1, 0 }, .{ .pinned = true, .expires_at_us = null });
    try store(registry, "fixture", 3, &.{ 1, 0 }, plain);
    try store(registry, "fixture", 4, &.{ 1, 0 }, plain);
    try store(registry, "fixture", 6, &.{ -1, 0 }, plain);
    try store(registry, "fixture", 7, &.{ 0, 1 }, plain);
    try s.remove(registry, "p", 3);
    // Pinned salience 1 outranks 0.8 x activation; equal salience falls back to the smaller id.
    try t.expectEqual([8]u64{ 2, 4, 5, 7, 0, 0, 0, 0 }, try ids(registry, 0));
    try t.expectEqual([8]u64{ 2, 4, 5, 7, 6, 0, 0, 0 }, try ids(registry, -1));
}

/// Expires after `remaining.*` more consultations.
const Countdown = struct {
    remaining: *usize,
    pub fn passed(self: Countdown) bool {
        if (self.remaining.* == 0) return true;
        self.remaining.* -= 1;
        return false;
    }
};

test "a deadline passing mid-scan or after the last record returns no partial answer" {
    const fixture = try Fixture.create(records, 7);
    defer fixture.deinit();
    const query = ask("wide", &fixture.vectors[0], 10, -1);
    const now = @import("../../platform/time.zig").micros();
    // 300 records: the clock is read at records 0, 64, 128, 192, 256 and once after the scan.
    var remaining: usize = 6;
    const complete = try scan(fixture.registry, "p", query, s.deadline(), now, Countdown{ .remaining = &remaining });
    try t.expectEqual(@as(usize, 10), complete.count);
    try t.expectEqual(@as(usize, 0), remaining);
    for ([_]usize{ 2, 5 }) |allowed| {
        remaining = allowed;
        try t.expectError(error.Deadline, scan(fixture.registry, "p", query, s.deadline(), now, Countdown{ .remaining = &remaining }));
        try t.expectEqual(@as(usize, 0), remaining);
    }
    const past = @import("../../platform/time.zig").nanoTimestamp() - 1;
    try t.expectError(error.Deadline, fixture.registry.nearest("p", query, past));
}

test "nearest changes nothing but the read counters" {
    const fixture = try Fixture.create(20, 3);
    defer fixture.deinit();
    const before = try fixture.registry.stats(s.deadline());
    const view = (try s.get(fixture.registry, "p", 5, s.deadline())).?;
    defer view.deinit();
    const record = view.snapshot();
    const found = try fixture.registry.nearest("p", ask("wide", &fixture.vectors[4], 5, -1), s.deadline());
    var after = try fixture.registry.stats(s.deadline());
    try t.expectEqual(before.searches + 1, after.searches);
    try t.expectEqual(before.matches + 1 + found.count, after.matches);
    after.searches = before.searches;
    after.matches = before.matches;
    try t.expectEqual(before.gets + 1, after.gets);
    after.gets = before.gets;
    try t.expectEqualDeep(before, after);
    const again = (try s.get(fixture.registry, "p", 5, s.deadline())).?;
    defer again.deinit();
    try t.expectEqual(record.access_count, again.snapshot().access_count);
    try t.expectEqual(record.last_accessed_at_us, again.snapshot().last_accessed_at_us);
    try t.expectEqualDeep(record.attention, again.snapshot().attention);
}
