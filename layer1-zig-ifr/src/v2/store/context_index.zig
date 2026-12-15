//! Derived per-pool contextual vector (`v_ctx`) index: unit-normalized f16 rows,
//! session linkage for on-demand damped Gram-Schmidt `v_delta`, and lazy i8_scaled HNSW.
const std = @import("std");
const Allocator = std.mem.Allocator;
const Budget = @import("budget.zig").Budget;
const Pool = @import("pool.zig").Pool;
const nearest_mod = @import("nearest.zig");
const search_mod = @import("search.zig");
const zone = @import("zone.zig");
const zone_scan = @import("zone_scan.zig");
const record = @import("../record.zig");
const NearestContext = @import("../protocol/private.zig").NearestContext;
const vectors = @import("../vectors.zig");
const hnsw = @import("../manifold/hnsw.zig");
const quant = @import("../manifold/quant.zig");
pub const Results = nearest_mod.Results;
pub const Hit = nearest_mod.Hit;
const RowMap = std.AutoHashMapUnmanaged(u64, []u8);
const stack_dim: usize = 1024;
pub const Index = struct {
    space_id: ?[]u8 = null,
    dim: u16 = 0,
    threshold: usize = @import("vector_index.zig").default_exact_threshold,
    rows: RowMap = .empty,
    prev_in_session: std.AutoHashMapUnmanaged(u64, u64) = .empty,
    session_last: std.StringHashMapUnmanaged(u64) = .empty,
    graph: ?hnsw.Hnsw = null,
    dead_count: usize = 0,
    degraded: bool = false,
    pub fn clearGraph(self: *Index, b: *Budget) void {
        if (self.graph) |*g| g.deinit(b.allocator());
        self.graph = null;
        self.dead_count = 0;
    }
    pub fn ready(self: *const Index) bool {
        return !self.degraded and self.graph != null and self.rows.count() > self.threshold;
    }
    pub const deinit = implDeinit;
    pub const validateVector = implValidateVector;
    pub const onPut = implOnPut;
    pub const onRemove = implOnRemove;
    pub const compactAfterDemote = implCompactAfterDemote;
    pub const rebuild = implRebuild;
};
fn implDeinit(self: *Index, b: *Budget) void {
    const a = b.allocator();
    self.clearGraph(b);
    var vals = self.rows.valueIterator();
    while (vals.next()) |slice| a.free(slice.*);
    self.rows.deinit(a);
    self.prev_in_session.deinit(a);
    var keys = self.session_last.keyIterator();
    while (keys.next()) |k| a.free(k.*);
    self.session_last.deinit(a);
    if (self.space_id) |sid| a.free(sid);
    self.* = .{};
}
fn degrade(self: *Index, b: *Budget) void {
    self.clearGraph(b);
    self.degraded = true;
}
fn implValidateVector(self: *const Index, emb: record.Embedding) !void {
    try @import("../validation.zig").identifier(emb.space_id);
    _ = try vectors.norm(emb.values);
    if (self.space_id) |sid| {
        if (!std.mem.eql(u8, sid, emb.space_id) or emb.values.len != self.dim) return error.InvalidVector;
    }
}
fn implOnPut(self: *Index, b: *Budget, node: *const @import("node.zig").Node) void {
    const ctx = node.record.memory.context_embedding orelse return self.onRemove(b, node.id);
    const a = b.allocator();
    if (self.space_id) |sid| {
        if (!std.mem.eql(u8, sid, ctx.space_id) or ctx.values.len != self.dim) return;
    } else {
        if (ctx.values.len == 0 or ctx.values.len > 8192) return;
        self.space_id = a.dupe(u8, ctx.space_id) catch return degrade(self, b);
        self.dim = @intCast(ctx.values.len);
    }
    const had = self.rows.contains(node.id);
    const row = upsertRow(self, a, node.id, ctx.values) catch return degrade(self, b);
    if (!had) if (node.record.session) |sess| linkSession(self, a, node.id, sess) catch degrade(self, b);
    updateGraphOnPut(self, b, node.id, row, had);
}
fn upsertRow(self: *Index, a: Allocator, id: u64, values: []const f32) ![]const u8 {
    if (self.rows.get(id)) |existing| {
        try vectors.encodeF16Unit(a, values, existing);
        return existing;
    }
    const buf = try a.alloc(u8, @as(usize, self.dim) * 2);
    errdefer a.free(buf);
    try vectors.encodeF16Unit(a, values, buf);
    try self.rows.put(a, id, buf);
    return buf;
}
fn linkSession(self: *Index, a: Allocator, id: u64, sess: @import("../protocol/payload.zig").Session) !void {
    var buf: [160]u8 = undefined;
    const label = std.fmt.bufPrint(&buf, "{s}:{s}", .{ @tagName(sess.kind), sess.id }) catch return;
    if (self.session_last.getPtr(label)) |last| {
        if (last.* != id) try self.prev_in_session.put(a, id, last.*);
        last.* = id;
        return;
    }
    const owned = try a.dupe(u8, label);
    errdefer a.free(owned);
    try self.session_last.put(a, owned, id);
}
fn updateGraphOnPut(self: *Index, b: *Budget, id: u64, row: []const u8, had: bool) void {
    if (self.degraded or self.dim == 0) return;
    if (self.graph == null) {
        if (self.rows.count() > self.threshold) self.rebuild(b);
        return;
    }
    const g = &self.graph.?;
    if (had) self.dead_count += 1;
    if (self.dead_count * 4 >= g.len()) return self.rebuild(b);
    insertRows(b.allocator(), g, id, row, null) catch degrade(self, b);
}
fn implOnRemove(self: *Index, b: *Budget, id: u64) void {
    _ = self.prev_in_session.remove(id);
    const removed = self.rows.fetchRemove(id) orelse return;
    b.allocator().free(removed.value);
    const g = &(self.graph orelse return);
    if (self.rows.count() == 0 or self.rows.count() < self.threshold / 2) return self.clearGraph(b);
    self.dead_count += 1;
    if (self.dead_count * 4 >= g.len()) self.rebuild(b);
}
fn implCompactAfterDemote(self: *Index, b: *Budget) void {
    if (self.graph == null) return;
    if (self.rows.count() == 0 or self.rows.count() <= self.threshold) return self.clearGraph(b);
    if (self.dead_count > 0) self.rebuild(b);
}
fn implRebuild(self: *Index, b: *Budget) void {
    if (self.degraded or self.dim == 0) return;
    const a = b.allocator();
    const fresh = buildGraph(a, self.dim, &self.rows) catch return degrade(self, b);
    if (self.graph) |*old| old.deinit(a);
    self.graph = fresh;
    self.dead_count = 0;
}
fn buildGraph(a: Allocator, dim: u16, rows: *const RowMap) !hnsw.Hnsw {
    var fresh = hnsw.Hnsw.init(.{ .dim = dim, .metric = .i8_scaled });
    errdefer fresh.deinit(a);
    try fresh.ensureTotalCapacity(a, rows.count());
    try insertRows(a, &fresh, 0, &.{}, rows);
    fresh.shrinkScratch(a);
    return fresh;
}
fn insertRows(a: Allocator, g: *hnsw.Hnsw, single_id: u64, single_row: []const u8, all: ?*const RowMap) !void {
    const dim: usize = g.params.dim;
    var sf: [stack_dim]f32 = undefined;
    var si: [4 + stack_dim]u8 = undefined;
    const hf = if (dim > stack_dim) try a.alloc(f32, dim) else null;
    defer if (hf) |buf| a.free(buf);
    const hi = if (dim > stack_dim) try a.alloc(u8, 4 + dim) else null;
    defer if (hi) |buf| a.free(buf);
    const fbuf = hf orelse sf[0..dim];
    const ibuf = hi orelse si[0 .. 4 + dim];
    if (all) |map| {
        var it = map.iterator();
        while (it.next()) |e| try insertEncoded(a, g, e.key_ptr.*, e.value_ptr.*, fbuf, ibuf);
    } else try insertEncoded(a, g, single_id, single_row, fbuf, ibuf);
}
fn insertEncoded(a: Allocator, g: *hnsw.Hnsw, id: u64, f16_row: []const u8, fbuf: []f32, ibuf: []u8) !void {
    try quant.decodeF16Row(f16_row, fbuf);
    _ = @import("../manifold/simd.zig").normalizeInPlace(fbuf);
    try quant.quantizeI8Row(fbuf, ibuf);
    try g.insert(a, id, ibuf);
}

pub fn nearest(registry: *@import("state.zig").Registry, pool_id: []const u8, input: NearestContext, deadline_ns: i128) !Results {
    return nearestContext(registry, pool_id, input, deadline_ns, @import("../../platform/time.zig").micros(), nearest_mod.Deadline{ .deadline_ns = deadline_ns });
}
pub fn nearestContext(registry: *@import("state.zig").Registry, pool_id: []const u8, input: NearestContext, deadline_ns: i128, now: u64, clock: anytype) !Results {
    try @import("../validation.zig").poolId(pool_id);
    try input.validate();
    try registry.mutex.lockUntil(deadline_ns);
    defer registry.mutex.unlock();
    registry.searches +|= 1;
    const pool = registry.pools.get(pool_id) orelse return error.PoolNotFound;
    if (pool.context.rows.count() == 0 and pool.zone.warm.count() == 0) return if (clock.passed()) error.Deadline else .{};
    try pool.context.validateVector(input.embedding);
    const q = input.embedding.values;
    const q_norm = try vectors.norm(q);
    var result: Results = if (pool.context.rows.count() > 0)
        try scanHot(registry.budget.allocator(), pool, input, q, q_norm, now, clock)
    else
        .{};
    if (zone.shouldScanWarm(pool, result.count, input.limit, input.since_us, input.until_us)) {
        try zone_scan.scanNearestContext(registry.budget.parent, registry.data_dir, pool, input, q, q_norm, now, clock, &result);
    }
    if (clock.passed()) return error.Deadline;
    registry.matches +|= result.count;
    return result;
}
fn scanHot(a: Allocator, pool: *const Pool, input: NearestContext, q: []const f32, q_norm: f64, now: u64, clock: anytype) !Results {
    const dim: usize = pool.context.dim;
    const mult: usize = if (input.delta_lambda > 0.0) 3 else 1;
    var sf: [stack_dim * 3]f32 = undefined;
    const hf = if (dim > stack_dim) try a.alloc(f32, dim * mult) else null;
    defer if (hf) |buf| a.free(buf);
    const fbuf = hf orelse sf[0 .. dim * mult];
    const unfiltered = input.tags.len == 0 and input.since_us == null and input.until_us == null;
    if (unfiltered and pool.context.ready()) {
        if (try scanIndexed(a, pool, input, q, q_norm, fbuf, now, clock)) |indexed| return indexed;
    }
    return try scanLinear(pool, input, q, q_norm, fbuf, now, clock);
}
fn scanLinear(pool: *const Pool, input: NearestContext, q: []const f32, q_norm: f64, fbuf: []f32, now: u64, clock: anytype) error{Deadline}!Results {
    var result: Results = .{};
    var it = pool.context.rows.iterator();
    while (it.next()) |entry| {
        const node = pool.records.get(entry.key_ptr.*) orelse continue;
        if (result.records_examined % 64 == 0 and clock.passed()) return error.Deadline;
        result.records_examined += 1;
        offer(&result, pool, node, entry.value_ptr.*, input, q, q_norm, fbuf, now);
    }
    return result;
}
fn scanIndexed(a: Allocator, pool: *const Pool, input: NearestContext, q: []const f32, q_norm: f64, fbuf: []f32, now: u64, clock: anytype) error{Deadline}!?Results {
    if (clock.passed()) return error.Deadline;
    const g = &(pool.context.graph orelse return null);
    if (g.len() == 0) return null;
    const dim: usize = pool.context.dim;
    var si: [4 + stack_dim]u8 = undefined;
    const hi = if (dim > stack_dim) a.alloc(u8, 4 + dim) catch return null else null;
    defer if (hi) |buf| a.free(buf);
    const q_row = hi orelse si[0 .. 4 + dim];
    vectors.normalizeF64(q, fbuf[0..dim]) catch return null;
    quant.quantizeI8Row(fbuf[0..dim], q_row) catch return null;
    var hits: std.ArrayListUnmanaged(hnsw.Hit) = .empty;
    defer hits.deinit(a);
    const cand_k = @min(g.len(), @max(@as(usize, 64), input.limit * 8));
    const ef: u16 = @intCast(@min(@as(usize, 512), @max(@as(usize, 128), cand_k)));
    g.search(a, q_row, cand_k, ef, &hits) catch return null;
    const ids = a.alloc(u64, hits.items.len) catch return null;
    defer a.free(ids);
    for (hits.items, ids) |hit, *dst| dst.* = hit.id;
    std.sort.pdq(u64, ids, {}, std.sort.asc(u64));
    return try rescore(pool, ids, input, q, q_norm, fbuf, now, clock);
}
fn rescore(pool: *const Pool, ids: []const u64, input: NearestContext, q: []const f32, q_norm: f64, fbuf: []f32, now: u64, clock: anytype) error{Deadline}!Results {
    var result: Results = .{};
    var prev_id: ?u64 = null;
    for (ids) |id| {
        if (prev_id != null and prev_id.? == id) continue;
        prev_id = id;
        const node = pool.records.get(id) orelse continue;
        const row = pool.context.rows.get(id) orelse continue;
        if (result.records_examined % 64 == 0 and clock.passed()) return error.Deadline;
        result.records_examined += 1;
        offer(&result, pool, node, row, input, q, q_norm, fbuf, now);
    }
    return result;
}
fn offer(res: *Results, pool: *const Pool, node: *const @import("node.zig").Node, row: []const u8, input: NearestContext, q: []const f32, q_norm: f64, fbuf: []f32, now: u64) void {
    const mem = node.record.memory;
    if (@import("../telemetry/attention.zig").expired(mem.retention, now) or !search_mod.tagged(mem.tags, input.tags)) return;
    if (!zone.inWindow(node.record.occurred_at_us, input.since_us, input.until_us)) return;
    const dim: usize = pool.context.dim;
    const curr = fbuf[0..dim];
    quant.decodeF16Row(row, curr) catch return;
    var scored: []const f32 = curr;
    if (input.delta_lambda > 0.0) {
        if (prevRow(&pool.context, node.id)) |p_row| {
            quant.decodeF16Row(p_row, fbuf[dim .. dim * 2]) catch return;
            @import("../manifold/delta.zig").dampedGramSchmidt(curr, fbuf[dim .. dim * 2], @floatCast(input.delta_lambda), fbuf[dim * 2 .. dim * 3]) catch return;
            scored = fbuf[dim * 2 .. dim * 3];
        }
    }
    const v_norm = vectors.norm(scored) catch 0.0;
    const score: f64 = if (v_norm > 0.0) nearest_mod.cosine(q, scored, q_norm, v_norm) else 0.0;
    if (score < input.minimum_score) return;
    search_mod.insert(res, Hit{ .memory_id = node.id, .score = score, .salience = salience(node.record, now) }, input.limit, earlier);
}
fn prevRow(idx: *const Index, id: u64) ?[]const u8 {
    const pid = idx.prev_in_session.get(id) orelse return null;
    return if (pid == id) null else idx.rows.get(pid);
}
fn salience(rec: record.Canonical, now: u64) f64 {
    if (rec.memory.retention.pinned) return 1;
    const elapsed: f64 = @floatFromInt(now -| rec.attention.updated_at_us);
    return 0.8 * (std.math.clamp(rec.attention.activation, 0, 1) * std.math.exp2(-elapsed / @as(f64, @floatFromInt(@max(rec.attention.half_life_us, 1)))));
}
fn key(v: f64) i64 {
    const b: i64 = @bitCast(v);
    return b ^ @as(i64, @bitCast(@as(u64, @bitCast(b >> 63)) >> 1));
}
fn earlier(a: Hit, b: Hit) bool {
    if (key(a.score) != key(b.score)) return key(a.score) > key(b.score);
    return if (key(a.salience) != key(b.salience)) key(a.salience) > key(b.salience) else a.memory_id < b.memory_id;
}
