//! Per-pool compact RAM zoning metadata for Warm records and Cold offload stubs.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
const Pool = @import("pool.zig").Pool;
const Node = @import("node.zig").Node;
const Shared = @import("shared.zig").Shared;
const io = @import("../storage/io.zig");
const proto = @import("../protocol/zone.zig");
pub const disk = @import("zone_disk.zig");

pub const WarmMeta = struct {
    memory_id: u64,
    tags: [][]u8,
    occurred_at_us: u64,
    pinned: bool,
    expires_at_us: ?u64,
    has_context: bool,
    warm_bytes: u64,
    payload_sha256: [32]u8,

    pub fn deinit(self: WarmMeta, a: std.mem.Allocator) void {
        freeStringSlice(a, self.tags);
    }
};

pub const ColdStub = struct {
    memory_id: u64,
    tags: [][]u8,
    occurred_at_us: u64,
    payload_sha256: [32]u8,
    cold_peers: [][]u8,

    pub fn deinit(self: ColdStub, a: std.mem.Allocator) void {
        freeStringSlice(a, self.tags);
        freeStringSlice(a, self.cold_peers);
    }
};

pub const PoolZone = struct {
    warm: std.AutoHashMapUnmanaged(u64, WarmMeta) = .empty,
    cold: std.AutoHashMapUnmanaged(u64, ColdStub) = .empty,
    last_demote_us: ?u64 = null,
    cold_offload_deferred_count: u64 = 0,

    pub fn deinit(self: *PoolZone, b: *Budget) void {
        const a = b.allocator();
        var wit = self.warm.valueIterator();
        while (wit.next()) |meta| meta.deinit(a);
        self.warm.deinit(a);
        var cit = self.cold.valueIterator();
        while (cit.next()) |stub| stub.deinit(a);
        self.cold.deinit(a);
        self.* = .{};
    }

    pub fn removeWarm(self: *PoolZone, b: *Budget, id: u64) bool {
        const removed = self.warm.fetchRemove(id) orelse return false;
        removed.value.deinit(b.allocator());
        return true;
    }

    pub fn removeCold(self: *PoolZone, b: *Budget, id: u64) bool {
        const removed = self.cold.fetchRemove(id) orelse return false;
        removed.value.deinit(b.allocator());
        return true;
    }

    pub fn counts(self: *const PoolZone, hot_count: usize) proto.ZoneCounts {
        return .{
            .hot = hot_count,
            .warm = self.warm.count(),
            .cold_stub = self.cold.count(),
        };
    }
};

pub fn cloneStrings(a: std.mem.Allocator, items: []const []const u8) ![][]u8 {
    if (items.len == 0) return &.{};
    const out = try a.alloc([]u8, items.len);
    var built: usize = 0;
    errdefer {
        for (out[0..built]) |s| a.free(s);
        a.free(out);
    }
    for (items, 0..) |item, idx| {
        out[idx] = try a.dupe(u8, item);
        built = idx + 1;
    }
    return out;
}

pub fn freeStringSlice(a: std.mem.Allocator, items: [][]u8) void {
    if (items.len == 0) return;
    for (items) |item| a.free(item);
    a.free(items);
}

pub fn makeWarmMeta(
    a: std.mem.Allocator,
    id: u64,
    tags: []const []const u8,
    occurred_at_us: u64,
    pinned: bool,
    expires_at_us: ?u64,
    has_context: bool,
    warm_bytes: u64,
    payload_sha256: [32]u8,
) !WarmMeta {
    return .{
        .memory_id = id,
        .tags = try cloneStrings(a, tags),
        .occurred_at_us = occurred_at_us,
        .pinned = pinned,
        .expires_at_us = expires_at_us,
        .has_context = has_context,
        .warm_bytes = warm_bytes,
        .payload_sha256 = payload_sha256,
    };
}

pub fn makeColdStub(
    a: std.mem.Allocator,
    id: u64,
    tags: []const []const u8,
    occurred_at_us: u64,
    payload_sha256: [32]u8,
    cold_peers: []const []const u8,
) !ColdStub {
    const owned_tags = try cloneStrings(a, tags);
    errdefer freeStringSlice(a, owned_tags);
    const owned_peers = try cloneStrings(a, cold_peers);
    return .{
        .memory_id = id,
        .tags = owned_tags,
        .occurred_at_us = occurred_at_us,
        .payload_sha256 = payload_sha256,
        .cold_peers = owned_peers,
    };
}

pub fn nodeHotBytes(node: *const Node) u64 {
    const mem = node.record.memory;
    var total: u64 = @sizeOf(Node) + @sizeOf(Shared);
    total += mem.content.len + mem.embedding.values.len * @sizeOf(f32);
    if (mem.context_embedding) |ctx| total += ctx.values.len * (@sizeOf(f32) + @sizeOf(f16));
    for (mem.tags) |tag| total += tag.len + @sizeOf([]const u8);
    for (mem.metadata.map.keys(), mem.metadata.map.values()) |k, v| total += k.len + v.len;
    total += @as(u64, node.doc_len) * @sizeOf(@import("lexical.zig").Posting);
    return total;
}

pub fn poolStats(pool: *const Pool) proto.ZoneStats {
    var hot_bytes: u64 = 0;
    var pinned_count: u64 = 0;
    var oldest_hot: ?u64 = null;
    var hit = pool.records.valueIterator();
    while (hit.next()) |node_ptr| {
        const node = node_ptr.*;
        hot_bytes += nodeHotBytes(node);
        if (node.record.memory.retention.pinned) pinned_count += 1;
        oldest_hot = minOpt(oldest_hot, node.record.occurred_at_us);
    }
    hot_bytes += graphBytes(pool);
    var warm_bytes: u64 = 0;
    var oldest_warm: ?u64 = null;
    var wit = pool.zone.warm.valueIterator();
    while (wit.next()) |meta| {
        warm_bytes += meta.warm_bytes;
        if (meta.pinned) pinned_count += 1;
        oldest_warm = minOpt(oldest_warm, meta.occurred_at_us);
    }
    return .{
        .hot_count = pool.records.count(),
        .warm_count = pool.zone.warm.count(),
        .cold_stub_count = pool.zone.cold.count(),
        .pinned_count = pinned_count,
        .hot_bytes = hot_bytes,
        .warm_bytes = warm_bytes,
        .oldest_hot_us = oldest_hot,
        .oldest_warm_us = oldest_warm,
        .last_demote_us = pool.zone.last_demote_us,
        .cold_offload_deferred_count = pool.zone.cold_offload_deferred_count,
    };
}

fn graphBytes(pool: *const Pool) u64 {
    var total: u64 = 0;
    if (pool.vectors.graph) |*g| total += @as(u64, g.len()) * (4 + pool.vectors.dim);
    if (pool.context.graph) |*g| total += @as(u64, g.len()) * (4 + pool.context.dim);
    return total;
}

fn minOpt(current: ?u64, value: u64) u64 {
    return if (current) |c| @min(c, value) else value;
}

pub fn inWindow(occurred_at_us: u64, since_us: ?u64, until_us: ?u64) bool {
    if (since_us) |s| if (occurred_at_us < s) return false;
    if (until_us) |u| if (occurred_at_us > u) return false;
    return true;
}

pub fn warmExpired(meta: WarmMeta, now: u64) bool {
    if (meta.pinned) return false;
    const exp = meta.expires_at_us orelse return false;
    return exp <= now;
}

pub fn tagsMatch(meta_tags: []const []u8, wanted: []const []const u8) bool {
    for (wanted) |w| {
        if (!hasTagOwned(meta_tags, w)) return false;
    }
    return true;
}

fn hasTagOwned(tags: []const []u8, wanted: []const u8) bool {
    for (tags) |t| if (std.mem.eql(u8, t, wanted)) return true;
    return false;
}

pub fn oldestHotUs(pool: *const Pool) ?u64 {
    var oldest: ?u64 = null;
    var it = pool.records.valueIterator();
    while (it.next()) |node| oldest = minOpt(oldest, node.*.record.occurred_at_us);
    return oldest;
}

pub fn shouldScanWarm(pool: *const Pool, hot_hits: usize, limit: usize, since_us: ?u64, until_us: ?u64) bool {
    if (pool.zone.warm.count() == 0) return false;
    if (hot_hits == 0 or hot_hits < limit) return true;
    if (since_us == null and until_us == null) return false;
    const oldest = oldestHotUs(pool) orelse return true;
    if (since_us) |s| if (s < oldest) return true;
    if (until_us) |u| if (u < oldest) return true;
    return false;
}

pub fn removePoolWarmFiles(data_dir: io.Dir, pool_id: []const u8, warm: *const std.AutoHashMapUnmanaged(u64, WarmMeta)) void {
    var it = warm.keyIterator();
    while (it.next()) |id| disk.removeWarmFile(data_dir, pool_id, id.*);
}

pub fn parseHex32(hex: []const u8) ![32]u8 {
    if (!proto.isLowerHex64(hex)) return error.CorruptStorage;
    var out: [32]u8 = undefined;
    _ = std.fmt.hexToBytes(&out, hex) catch return error.CorruptStorage;
    return out;
}
