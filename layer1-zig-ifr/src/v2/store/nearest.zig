//! Recall by pattern: exact linear cosine scan, or derived HNSW candidates rescored in exact f64.
//!
//! Read-only: the scan changes nothing but the counters shared with exact search. Cosine uses a fixed f64
//! accumulation order,
//! expired records skipped, all-match tags, `score < minimum_score` dropped, and ties broken by
//! salience at `now` and then by the smaller memory id.
const std = @import("std");
const Registry = @import("state.zig").Registry;
const Pool = @import("pool.zig").Pool;
const Node = @import("node.zig").Node;
const hnsw = @import("../manifold/hnsw.zig");
const Nearest = @import("../protocol/private.zig").Nearest;
const Canonical = @import("../record.zig").Canonical;
const zone = @import("zone.zig");
const zone_scan = @import("zone_scan.zig");
const time = @import("../../platform/time.zig");
pub const Hit = struct { memory_id: u64, score: f64, salience: f64 };
pub const Results = struct { hits: [100]Hit = undefined, count: usize = 0, records_examined: usize = 0 };
/// Check the request deadline once per this many records.
const check_interval = 64;

/// The production clock: the request's monotonic deadline.
pub const Deadline = struct {
    deadline_ns: i128,
    pub fn passed(self: Deadline) bool {
        return time.nanoTimestamp() >= self.deadline_ns;
    }
};

pub fn nearest(self: *Registry, pool_id: []const u8, input: Nearest, deadline_ns: i128) !Results {
    return scan(self, pool_id, input, deadline_ns, time.micros(), Deadline{ .deadline_ns = deadline_ns });
}

/// `clock.passed()` decides expiry mid-scan; an expired scan returns no partial answer.
pub fn scan(self: *Registry, pool_id: []const u8, input: Nearest, deadline_ns: i128, now: u64, clock: anytype) !Results {
    try @import("../validation.zig").poolId(pool_id);
    try input.validate();
    try self.mutex.lockUntil(deadline_ns);
    defer self.mutex.unlock();
    self.searches +|= 1;
    const pool = self.pools.get(pool_id) orelse return error.PoolNotFound;
    try pool.descriptor.vector_space.validateVector(input.embedding);
    const query = input.embedding.values;
    const query_norm = try @import("../vectors.zig").norm(query);
    var result = try scanHot(self.budget.allocator(), pool, input, query, query_norm, now, clock);
    if (zone.shouldScanWarm(pool, result.count, input.limit, input.since_us, input.until_us)) {
        try zone_scan.scanNearest(self.budget.parent, self.data_dir, pool, input, query, query_norm, now, clock, &result);
    }
    if (clock.passed()) return error.Deadline;
    self.matches +|= result.count;
    return result;
}

fn scanHot(a: std.mem.Allocator, pool: *const Pool, input: Nearest, query: []const f32, query_norm: f64, now: u64, clock: anytype) error{Deadline}!Results {
    const unfiltered = input.tags.len == 0 and input.since_us == null and input.until_us == null;
    if (unfiltered and pool.vectors.ready(pool.records.count())) {
        if (try scanIndexed(a, pool, input, query, query_norm, now, clock)) |indexed| return indexed;
    }
    var result: Results = .{};
    var records = pool.records.valueIterator();
    while (records.next()) |node| {
        if (result.records_examined % check_interval == 0 and clock.passed()) return error.Deadline;
        result.records_examined += 1;
        offer(&result, node.*, input, query, query_norm, now);
    }
    return result;
}

fn scanIndexed(
    a: std.mem.Allocator,
    pool: *const Pool,
    input: Nearest,
    query: []const f32,
    query_norm: f64,
    now: u64,
    clock: anytype,
) error{Deadline}!?Results {
    if (clock.passed()) return error.Deadline;
    var hits: std.ArrayListUnmanaged(hnsw.Hit) = .empty;
    defer hits.deinit(a);
    const ok = pool.vectors.searchCandidates(a, query, input.limit, &hits) catch |err| switch (err) {
        error.OutOfMemory => return null,
    };
    if (!ok) return null;
    const ids = a.alloc(u64, hits.items.len) catch return null;
    defer a.free(ids);
    for (hits.items, ids) |hit, *dst| dst.* = hit.id;
    std.sort.pdq(u64, ids, {}, std.sort.asc(u64));
    return try rescoreCandidates(pool, ids, input, query, query_norm, now, clock);
}

fn rescoreCandidates(
    pool: *const Pool,
    ids: []const u64,
    input: Nearest,
    query: []const f32,
    query_norm: f64,
    now: u64,
    clock: anytype,
) error{Deadline}!Results {
    var result: Results = .{};
    var prev: ?u64 = null;
    for (ids) |id| {
        if (prev != null and prev.? == id) continue;
        prev = id;
        const node = pool.records.get(id) orelse continue;
        if (result.records_examined % check_interval == 0 and clock.passed()) return error.Deadline;
        result.records_examined += 1;
        offer(&result, node, input, query, query_norm, now);
    }
    return result;
}

fn offer(result: *Results, node: *const Node, input: Nearest, query: []const f32, query_norm: f64, now: u64) void {
    const memory = node.record.memory;
    if (@import("../telemetry/attention.zig").expired(memory.retention, now)) return;
    if (!zone.inWindow(node.record.occurred_at_us, input.since_us, input.until_us)) return;
    if (!@import("search.zig").tagged(memory.tags, input.tags)) return;
    const score = cosine(query, memory.embedding.values, query_norm, node.shared.norm);
    if (score < input.minimum_score) return;
    @import("search.zig").insert(result, Hit{ .memory_id = node.id, .score = score, .salience = salience(node.record, now) }, input.limit, earlier);
}

pub fn cosine(query: []const f32, stored: []const f32, query_norm: f64, stored_norm: f64) f64 {
    std.debug.assert(query.len == stored.len);
    return std.math.clamp(dot(query, stored) / (query_norm * stored_norm), -1, 1);
}

/// Four f64 lanes fused-multiply-added, summed lane by lane, then the scalar tail.
fn dot(a: []const f32, b: []const f32) f64 {
    const end = a.len / 4 * 4;
    var lanes: @Vector(4, f64) = @splat(0);
    var offset: usize = 0;
    while (offset < end) : (offset += 4) {
        const left: @Vector(4, f64) = @floatCast(@as(@Vector(4, f32), a[offset..][0..4].*));
        const right: @Vector(4, f64) = @floatCast(@as(@Vector(4, f32), b[offset..][0..4].*));
        lanes = @mulAdd(@Vector(4, f64), left, right, lanes);
    }
    var tail: f64 = 0;
    for (a[end..], b[end..]) |x, y| tail += @as(f64, x) * @as(f64, y);
    return lanes[0] + lanes[1] + lanes[2] + lanes[3] + tail;
}

/// Pinned records have salience 1; other records use 0.8 times decayed activation.
pub fn salience(record: Canonical, now: u64) f64 {
    if (record.memory.retention.pinned) return 1;
    const elapsed: f64 = @floatFromInt(now -| record.attention.updated_at_us);
    const half_life: f64 = @floatFromInt(@max(record.attention.half_life_us, 1));
    return 0.8 * (std.math.clamp(record.attention.activation, 0, 1) * std.math.exp2(-elapsed / half_life));
}

/// IEEE total order, as Rust's f64::total_cmp.
fn key(value: f64) i64 {
    const bits: i64 = @bitCast(value);
    return bits ^ @as(i64, @bitCast(@as(u64, @bitCast(bits >> 63)) >> 1));
}

pub fn earlier(a: Hit, b: Hit) bool {
    if (key(a.score) != key(b.score)) return key(a.score) > key(b.score);
    if (key(a.salience) != key(b.salience)) return key(a.salience) > key(b.salience);
    return a.memory_id < b.memory_id;
}
