//! Derived HNSW vector index: lazy promotion, recall, replace dedup, compaction, OOM, tags, deadline.
const std = @import("std");
const t = std.testing;
const Registry = @import("state.zig").Registry;
const Pool = @import("pool.zig").Pool;
const Nearest = @import("../protocol/private.zig").Nearest;
const nearest = @import("nearest.zig");
const s = @import("test_support.zig");

const dim = 128;
const low_threshold = 64;
const Pair = struct { id: u64, score: f64 };
const Countdown = struct {
    remaining: *usize,
    pub fn passed(self: Countdown) bool {
        if (self.remaining.* == 0) return true;
        self.remaining.* -= 1;
        return false;
    }
};

fn desc(_: void, a: Pair, b: Pair) bool {
    return a.score > b.score or (a.score == b.score and a.id < b.id);
}
fn setup() !struct { reg: *Registry, pool: *Pool } {
    const reg = try Registry.create(t.allocator, 64 * 1024 * 1024);
    errdefer reg.deinit();
    try s.createPoolSpace(reg, "p", 10_000, .{ .id = "v128", .dimensions = dim, .mode = .caller });
    const pool = reg.pools.get("p").?;
    pool.vectors.threshold = low_threshold;
    return .{ .reg = reg, .pool = pool };
}

fn putVec(reg: *Registry, id: u64, seq: u64, values: []const f32, tags: []const []const u8) !void {
    var buf: [32]u8 = undefined;
    const text = try std.fmt.bufPrint(&buf, "vec {d}", .{id});
    const body = try s.canonicalShaped(t.allocator, id, text, seq, "v128", values, .{ .tags = tags });
    defer t.allocator.free(body);
    var tx = try reg.begin(s.deadline());
    defer tx.deinit();
    try tx.preparePut("p", body);
    tx.apply();
}

fn fillScaled(rand: std.Random, center: []const f32, spread: f32, out: []f32) void {
    const scale: f32 = 0.1 * @exp(rand.float(f32) * @log(@as(f32, 500.0)));
    for (out, center) |*dst, c| dst.* = (c + (rand.float(f32) * 2 - 1) * spread) * scale;
}
fn fillRand(rand: std.Random, out: []f32) void {
    for (out) |*dst| dst.* = rand.float(f32) * 2 - 1;
}

fn refCosine(a: []const f32, b: []const f32) f64 {
    var dot: f64 = 0;
    var la: f64 = 0;
    var lb: f64 = 0;
    for (a, b) |x, y| {
        dot += @as(f64, x) * y;
        la += @as(f64, x) * x;
        lb += @as(f64, y) * y;
    }
    return std.math.clamp(dot / (@sqrt(la) * @sqrt(lb)), -1, 1);
}

fn expectNoDupIds(hits: []const nearest.Hit) !void {
    for (hits, 0..) |a, i| for (hits[i + 1 ..]) |b| try t.expect(a.memory_id != b.memory_id);
}
fn countOverlap(hits: []const nearest.Hit, top: []const Pair) usize {
    var matched: usize = 0;
    for (hits) |h| for (top) |w| if (h.memory_id == w.id) {
        matched += 1;
    };
    return matched;
}
fn ask(values: []const f32, limit: usize, tags: []const []const u8) Nearest {
    return .{ .embedding = .{ .space_id = "v128", .values = values }, .limit = limit, .minimum_score = -1, .tags = tags };
}

test "vector index lazily promotes only above threshold" {
    const fx = try setup();
    defer fx.reg.deinit();
    var prng = std.Random.DefaultPrng.init(0x1111);
    var v: [dim]f32 = undefined;
    for (1..low_threshold + 1) |id| {
        fillRand(prng.random(), &v);
        try putVec(fx.reg, id, id, &v, &.{"kept"});
    }
    try t.expect(fx.pool.vectors.graph == null and !fx.pool.vectors.ready(low_threshold));
    try t.expectEqual(@as(usize, low_threshold), (try fx.reg.nearest("p", ask(&v, 1, &.{}), s.deadline())).records_examined);
    fillRand(prng.random(), &v);
    try putVec(fx.reg, low_threshold + 1, low_threshold + 1, &v, &.{"kept"});
    try t.expect(fx.pool.vectors.graph != null and fx.pool.vectors.ready(low_threshold + 1));
    const idx = try fx.reg.nearest("p", ask(&v, 1, &.{}), s.deadline());
    try t.expect(fx.pool.vectors.graph.?.len() == low_threshold + 1 and idx.records_examined == 64);
    try t.expectEqual(@as(u64, low_threshold + 1), idx.hits[0].memory_id);
}

test "recall@10 is >= 0.98 on 250 clustered unnormalized 128-D vectors" {
    const n = 250;
    const fx = try setup();
    defer fx.reg.deinit();
    var prng = std.Random.DefaultPrng.init(0x2222);
    var centers: [8][dim]f32 = undefined;
    for (&centers) |*c| fillRand(prng.random(), c);
    const vecs = try t.allocator.alloc([dim]f32, n);
    defer t.allocator.free(vecs);
    for (vecs, 1..) |*v, id| {
        fillScaled(prng.random(), &centers[id % centers.len], 0.25, v);
        try putVec(fx.reg, id, id, v, &.{"kept"});
    }
    const pairs = try t.allocator.alloc(Pair, n);
    defer t.allocator.free(pairs);
    var q: [dim]f32 = undefined;
    var matched: usize = 0;
    for (0..20) |qi| {
        fillScaled(prng.random(), &centers[qi % centers.len], 0.3, &q);
        for (vecs, pairs, 1..) |v, *p, id| p.* = .{ .id = id, .score = refCosine(&q, &v) };
        std.mem.sort(Pair, pairs, {}, desc);
        const res = try fx.reg.nearest("p", ask(&q, 10, &.{}), s.deadline());
        try t.expect(res.count == 10 and res.records_examined < n);
        try t.expectApproxEqAbs(refCosine(&q, &vecs[res.hits[0].memory_id - 1]), res.hits[0].score, 1e-12);
        matched += countOverlap(res.hits[0..10], pairs[0..10]);
    }
    try t.expect(@as(f64, @floatFromInt(matched)) / 200.0 >= 0.98);
}

test "replacing existing ids deduplicates and rescores against new vector" {
    const fx = try setup();
    defer fx.reg.deinit();
    var prng = std.Random.DefaultPrng.init(0x3333);
    var old10: [dim]f32 = undefined;
    var v: [dim]f32 = undefined;
    for (1..81) |id| {
        fillRand(prng.random(), &v);
        if (id == 10) old10 = v;
        try putVec(fx.reg, id, id, &v, &.{"kept"});
    }
    var new10: [dim]f32 = undefined;
    for (&new10, old10) |*dst, x| dst.* = -x * 3.0;
    try putVec(fx.reg, 10, 100, &new10, &.{"kept"});
    for (11..16) |id| {
        fillRand(prng.random(), &v);
        try putVec(fx.reg, id, 100 + id, &v, &.{"kept"});
    }
    try t.expect(fx.pool.vectors.dead_count == 6 and fx.pool.vectors.graph.?.len() == 86);
    const hit_new = try fx.reg.nearest("p", ask(&new10, 10, &.{}), s.deadline());
    try expectNoDupIds(hit_new.hits[0..hit_new.count]);
    try t.expectEqual(@as(u64, 10), hit_new.hits[0].memory_id);
    try t.expectApproxEqAbs(@as(f64, 1.0), hit_new.hits[0].score, 1e-12);
    const hit_old = try fx.reg.nearest("p", ask(&old10, 10, &.{}), s.deadline());
    try expectNoDupIds(hit_old.hits[0..hit_old.count]);
    for (hit_old.hits[0..hit_old.count]) |h| try t.expect(h.memory_id != 10 or h.score < -0.99);
}

test "compaction rebuilds at 25 percent dead and drops below half threshold" {
    const fx = try setup();
    defer fx.reg.deinit();
    var prng = std.Random.DefaultPrng.init(0x4444);
    var v: [dim]f32 = undefined;
    for (1..101) |id| {
        fillRand(prng.random(), &v);
        try putVec(fx.reg, id, id, &v, &.{"kept"});
    }
    for (1..25) |id| try s.remove(fx.reg, "p", id);
    try t.expect(fx.pool.vectors.dead_count == 24 and fx.pool.vectors.graph.?.len() == 100);
    try s.remove(fx.reg, "p", 25);
    try t.expect(fx.pool.vectors.dead_count == 0 and fx.pool.vectors.graph.?.len() == 75);
    for (26..69) |id| try s.remove(fx.reg, "p", id);
    try t.expect(fx.pool.vectors.graph != null);
    try s.remove(fx.reg, "p", 69);
    try t.expect(fx.pool.vectors.graph == null and !fx.pool.vectors.degraded);
}

test "tight budget OOM degrades index cleanly with exact fallback and zero leaks" {
    const fx = try setup();
    defer fx.reg.deinit();
    var prng = std.Random.DefaultPrng.init(0x5555);
    var v: [dim]f32 = undefined;
    for (1..low_threshold + 1) |id| {
        fillRand(prng.random(), &v);
        try putVec(fx.reg, id, id, &v, &.{"kept"});
    }
    fillRand(prng.random(), &v);
    const body = try s.canonicalShaped(t.allocator, 65, "vec 65", 65, "v128", &v, .{});
    defer t.allocator.free(body);
    {
        var tx = try fx.reg.begin(s.deadline());
        defer tx.deinit();
        try tx.preparePut("p", body);
        fx.reg.budget.limit = fx.reg.budget.used.load(.acquire) + 9 * 1024;
        tx.apply();
    }
    try t.expect(fx.pool.vectors.degraded and fx.pool.vectors.graph == null);
    const res = try fx.reg.nearest("p", ask(&v, 5, &.{}), s.deadline());
    try t.expect(res.records_examined == 65 and res.hits[0].memory_id == 65);
    try t.expectApproxEqAbs(@as(f64, 1.0), res.hits[0].score, 1e-12);
}

test "tag-filtered queries stay exact, query OOM falls back, and deadlines fail closed" {
    const fx = try setup();
    defer fx.reg.deinit();
    var prng = std.Random.DefaultPrng.init(0x6666);
    var v: [dim]f32 = undefined;
    for (1..91) |id| {
        fillRand(prng.random(), &v);
        try putVec(fx.reg, id, id, &v, if (id <= 5) &.{"special"} else &.{"kept"});
    }
    const tagged = try fx.reg.nearest("p", ask(&v, 10, &.{"special"}), s.deadline());
    try t.expect(tagged.count == 5 and tagged.records_examined == 90);
    const past = @import("../../platform/time.zig").nanoTimestamp() - 1;
    try t.expectError(error.Deadline, fx.reg.nearest("p", ask(&v, 10, &.{}), past));
    const now = @import("../../platform/time.zig").micros();
    for ([_]usize{ 0, 1, 2 }) |allowed| {
        var rem = allowed;
        try t.expectError(error.Deadline, nearest.scan(fx.reg, "p", ask(&v, 10, &.{}), s.deadline(), now, Countdown{ .remaining = &rem }));
    }
    fx.reg.budget.limit = fx.reg.budget.used.load(.acquire);
    const fallback = try fx.reg.nearest("p", ask(&v, 5, &.{}), s.deadline());
    try t.expect(fallback.records_examined == 90 and fallback.hits[0].memory_id == 90);
}
