//! Exact byte comparison after Bloom/hash filtering, never hash identity.
const std = @import("std");
const State = @import("state.zig").Registry;
const Node = @import("node.zig").Node;
const Search = @import("../protocol/payload.zig").Search;
const zone = @import("zone.zig");
const zone_scan = @import("zone_scan.zig");
pub const Hit = struct { memory_id: u64, score: f64 = 1, activation: f64 = 0 };
pub const Results = struct { hits: [100]Hit = undefined, count: usize = 0, records_examined: usize = 0 };

pub fn search(self: *State, pool_id: []const u8, input: Search, deadline_ns: i128) !Results {
    return at(self, pool_id, input, deadline_ns, @import("../../platform/time.zig").micros());
}

pub fn at(self: *State, pool_id: []const u8, input: Search, deadline_ns: i128, now: u64) !Results {
    try @import("../validation.zig").poolId(pool_id);
    try input.validate();
    try self.mutex.lockUntil(deadline_ns);
    defer self.mutex.unlock();
    self.searches +|= 1;
    const pool = self.pools.get(pool_id) orelse return error.PoolNotFound;
    const hash = @import("../../kernel/hash.zig").murmurHash3(0x12345678)(input.query);
    var result: Results = .{};
    if (@import("../../platform/time.zig").nanoTimestamp() >= deadline_ns) return error.Deadline;
    if (pool.maybe(hash)) try scanHot(pool, hash, input, now, deadline_ns, &result);
    if (zone.shouldScanWarm(pool, result.count, input.top_k, input.since_us, input.until_us)) {
        try zone_scan.scanSearch(self.budget.parent, self.data_dir, pool, input, now, deadline_ns, &result);
    }
    if (@import("../../platform/time.zig").nanoTimestamp() >= deadline_ns) return error.Deadline;
    self.matches +|= result.count;
    return result;
}

fn scanHot(pool: *const @import("pool.zig").Pool, hash: u64, input: Search, now: u64, deadline_ns: i128, result: *Results) !void {
    var next = pool.contents.get(hash);
    while (next) |node| {
        result.records_examined += 1;
        if (@import("../../platform/time.zig").nanoTimestamp() >= deadline_ns) return error.Deadline;
        next = node.next;
        if (@import("../telemetry/attention.zig").expired(node.record.memory.retention, now)) continue;
        if (!zone.inWindow(node.record.occurred_at_us, input.since_us, input.until_us)) continue;
        if (matches(node, input)) insert(result, Hit{ .memory_id = node.id, .activation = @import("../telemetry/attention.zig").decay(node.record.attention, now) }, input.top_k, earlier);
    }
}

fn matches(node: *const Node, input: Search) bool {
    return std.mem.eql(u8, node.record.memory.content, input.query) and tagged(node.record.memory.tags, input.tags);
}

/// All-match tags, shared by exact and nearest search.
pub fn tagged(tags: []const []const u8, wanted: []const []const u8) bool {
    for (wanted) |tag| {
        if (!hasTag(tags, tag)) return false;
    }
    return true;
}

fn hasTag(tags: []const []const u8, wanted: []const u8) bool {
    for (tags) |tag| if (std.mem.eql(u8, tag, wanted)) return true;
    return false;
}

pub fn earlier(a: Hit, b: Hit) bool {
    return a.activation > b.activation or (a.activation == b.activation and a.memory_id < b.memory_id);
}

/// Keeps `result.hits[0..count]` sorted by `before`, at most `limit` long.
pub fn insert(result: anytype, hit: anytype, limit: usize, comptime before: fn (@TypeOf(hit), @TypeOf(hit)) bool) void {
    var index = result.count;
    if (index == limit) {
        if (!before(hit, result.hits[index - 1])) return;
        index -= 1;
    } else result.count += 1;
    while (index > 0 and before(hit, result.hits[index - 1])) : (index -= 1) result.hits[index] = result.hits[index - 1];
    result.hits[index] = hit;
}
