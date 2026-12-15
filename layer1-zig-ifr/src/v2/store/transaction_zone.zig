//! Atomic transaction staging and infallible apply for Hot / Warm / ColdStub transitions.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
const State = @import("state.zig").Registry;
const Pool = @import("pool.zig").Pool;
const Node = @import("node.zig").Node;
const lex = @import("lexical.zig");
const zone = @import("zone.zig");
const proto = @import("../protocol/zone.zig");
const record = @import("../record.zig");

pub const DemoteSpec = struct {
    id: u64,
    payload_sha256: [32]u8,
    stored_bytes: u64,
    cold_peers: []const []const u8 = &.{},
};

pub const ZoneDemoteChange = struct {
    pool: *Pool,
    target_zone: proto.TargetZone,
    demoted_at_us: u64,
    warm_entries: []zone.WarmMeta = &.{},
    cold_entries: []zone.ColdStub = &.{},
};

pub const ZonePromoteChange = struct {
    pool: *Pool,
    nodes: []*Node = &.{},
    lexical: []lex.PreparedDoc = &.{},
};

pub const ZoneWarmRestoreChange = struct {
    pool: *Pool,
    meta: zone.WarmMeta,
    demoted_at_us: u64,
    context_space_id: ?[]u8 = null,
    context_dim: u16 = 0,
};

pub const ZoneColdRestoreChange = struct {
    pool: *Pool,
    stub: zone.ColdStub,
    demoted_at_us: u64,
};

pub fn prepareZoneDemote(
    state: *State,
    pool: *Pool,
    target_zone: proto.TargetZone,
    demoted_at_us: u64,
    specs: []const DemoteSpec,
) !ZoneDemoteChange {
    return switch (target_zone) {
        .warm => prepareDemoteWarm(state, pool, demoted_at_us, specs),
        .cold => prepareDemoteCold(state, pool, demoted_at_us, specs),
    };
}

fn prepareDemoteWarm(state: *State, pool: *Pool, demoted_at_us: u64, specs: []const DemoteSpec) !ZoneDemoteChange {
    const a = state.budget.allocator();
    var list: std.ArrayList(zone.WarmMeta) = .empty;
    errdefer freeWarmList(a, &list);
    for (specs) |spec| {
        const node = pool.records.get(spec.id) orelse continue;
        if (node.record.memory.retention.pinned) continue;
        if (state.data_dir) |dir| {
            try zone.disk.ensureWarmFile(state.budget.parent, dir, pool.id, node.record, spec.payload_sha256);
        }
        const meta = try warmMetaFromRecord(a, spec.id, node.record, spec.stored_bytes, spec.payload_sha256);
        errdefer meta.deinit(a);
        try list.append(a, meta);
    }
    try pool.zone.warm.ensureUnusedCapacity(a, @intCast(list.items.len));
    return .{
        .pool = pool,
        .target_zone = .warm,
        .demoted_at_us = demoted_at_us,
        .warm_entries = try list.toOwnedSlice(a),
    };
}

fn prepareDemoteCold(state: *State, pool: *Pool, demoted_at_us: u64, specs: []const DemoteSpec) !ZoneDemoteChange {
    const a = state.budget.allocator();
    var list: std.ArrayList(zone.ColdStub) = .empty;
    errdefer freeColdList(a, &list);
    for (specs) |spec| {
        const stub = (try buildColdStub(a, pool, spec)) orelse continue;
        errdefer stub.deinit(a);
        try list.append(a, stub);
    }
    try pool.zone.cold.ensureUnusedCapacity(a, @intCast(list.items.len));
    return .{
        .pool = pool,
        .target_zone = .cold,
        .demoted_at_us = demoted_at_us,
        .cold_entries = try list.toOwnedSlice(a),
    };
}

fn buildColdStub(a: std.mem.Allocator, pool: *const Pool, spec: DemoteSpec) !?zone.ColdStub {
    if (pool.zone.warm.get(spec.id)) |meta| {
        if (meta.pinned) return null;
        return try zone.makeColdStub(a, spec.id, meta.tags, meta.occurred_at_us, spec.payload_sha256, spec.cold_peers);
    }
    if (pool.records.get(spec.id)) |node| {
        if (node.record.memory.retention.pinned) return null;
        return try zone.makeColdStub(a, spec.id, node.record.memory.tags, node.record.occurred_at_us, spec.payload_sha256, spec.cold_peers);
    }
    return null;
}

pub fn applyZoneDemote(state: *State, change: *ZoneDemoteChange) void {
    const a = state.budget.allocator();
    if (change.target_zone == .warm) {
        applyDemoteWarm(state, change);
        if (change.warm_entries.len > 0) a.free(change.warm_entries);
        change.warm_entries = &.{};
        return;
    }
    applyDemoteCold(state, change);
    if (change.cold_entries.len > 0) a.free(change.cold_entries);
    change.cold_entries = &.{};
}

fn applyDemoteWarm(state: *State, change: *ZoneDemoteChange) void {
    const a = state.budget.allocator();
    for (change.warm_entries) |meta| {
        _ = change.pool.evictHot(state.budget, meta.memory_id);
        _ = change.pool.zone.removeCold(state.budget, meta.memory_id);
        if (change.pool.zone.warm.fetchRemove(meta.memory_id)) |old| old.value.deinit(a);
        change.pool.zone.warm.putAssumeCapacity(meta.memory_id, meta);
    }
    if (change.warm_entries.len > 0) {
        change.pool.compactAfterDemote(state.budget);
        change.pool.zone.last_demote_us = change.demoted_at_us;
    }
}

fn applyDemoteCold(state: *State, change: *ZoneDemoteChange) void {
    const a = state.budget.allocator();
    for (change.cold_entries) |stub| {
        if (change.pool.zone.removeWarm(state.budget, stub.memory_id)) {
            state.record_count -= 1;
        } else if (change.pool.evictHot(state.budget, stub.memory_id)) {
            state.record_count -= 1;
        }
        if (change.pool.zone.cold.fetchRemove(stub.memory_id)) |old| old.value.deinit(a);
        change.pool.zone.cold.putAssumeCapacity(stub.memory_id, stub);
    }
    if (change.cold_entries.len > 0) {
        change.pool.compactAfterDemote(state.budget);
        change.pool.zone.last_demote_us = change.demoted_at_us;
    }
}

pub fn abortZoneDemote(b: *Budget, change: *ZoneDemoteChange) void {
    const a = b.allocator();
    for (change.warm_entries) |meta| meta.deinit(a);
    if (change.warm_entries.len > 0) a.free(change.warm_entries);
    change.warm_entries = &.{};
    for (change.cold_entries) |stub| stub.deinit(a);
    if (change.cold_entries.len > 0) a.free(change.cold_entries);
    change.cold_entries = &.{};
}

pub fn prepareZonePromote(state: *State, pool: *Pool, bodies: []const []const u8) !ZonePromoteChange {
    if (bodies.len == 0) return .{ .pool = pool };
    const budget = state.budget;
    const a = budget.allocator();
    const nodes = try a.alloc(*Node, bodies.len);
    var built: usize = 0;
    errdefer {
        for (nodes[0..built]) |n| n.release();
        a.free(nodes);
    }
    var new_hot: usize = 0;
    for (bodies, 0..) |body, idx| {
        const node = try Node.create(budget, body);
        nodes[idx] = node;
        built = idx + 1;
        try pool.descriptor.vector_space.validateVector(node.record.memory.embedding);
        if (!pool.records.contains(node.id)) new_hot += 1;
    }
    if (pool.records.count() + new_hot > pool.descriptor.capacity) return error.Capacity;
    try validateContextBatch(pool, nodes);
    try pool.records.ensureUnusedCapacity(a, @intCast(new_hot));
    try pool.contents.ensureUnusedCapacity(a, @intCast(bodies.len));
    const lex_docs = try pool.lexical.prepareSlice(budget, nodes, bodies.len - new_hot);
    return .{ .pool = pool, .nodes = nodes, .lexical = lex_docs };
}

fn validateContextBatch(pool: *const Pool, nodes: []const *Node) !void {
    var first_id: ?[]const u8 = null;
    var first_dim: usize = 0;
    for (nodes) |node| {
        const ctx = node.record.memory.context_embedding orelse continue;
        try pool.context.validateVector(ctx);
        if (first_id) |sid| {
            if (!std.mem.eql(u8, sid, ctx.space_id) or ctx.values.len != first_dim) return error.InvalidVector;
        } else {
            first_id = ctx.space_id;
            first_dim = ctx.values.len;
        }
    }
}

pub fn applyZonePromote(state: *State, change: *ZonePromoteChange) void {
    const a = state.budget.allocator();
    for (change.nodes, 0..) |node, idx| {
        const was_hot = change.pool.records.contains(node.id);
        const was_warm = change.pool.zone.removeWarm(state.budget, node.id);
        _ = change.pool.zone.removeCold(state.budget, node.id);
        if (!was_hot and !was_warm) state.record_count += 1;
        change.pool.replace(state.budget, node, &change.lexical[idx]);
    }
    if (change.lexical.len > 0) a.free(change.lexical);
    if (change.nodes.len > 0) a.free(change.nodes);
    change.lexical = &.{};
    change.nodes = &.{};
}

pub fn abortZonePromote(b: *Budget, change: *ZonePromoteChange) void {
    lex.Index.freePreparedSlice(b, change.lexical);
    change.lexical = &.{};
    for (change.nodes) |node| node.release();
    if (change.nodes.len > 0) b.allocator().free(change.nodes);
    change.nodes = &.{};
}

pub fn prepareZoneWarmRestore(state: *State, pool: *Pool, rec: record.Canonical, demoted_at_us: u64) !ZoneWarmRestoreChange {
    const id = try record.positive(rec.memory.memory_id);
    try pool.descriptor.vector_space.validateVector(rec.memory.embedding);
    if (rec.memory.context_embedding) |ctx| try pool.context.validateVector(ctx);
    const encoded = try zone.disk.encodeCanonicalBody(state.budget.parent, pool.id, rec);
    defer state.budget.parent.free(encoded.bytes);
    if (state.data_dir) |dir| {
        if (!zone.disk.hasVerifiedWarmFile(state.budget.parent, dir, pool.id, id, encoded.sha256)) {
            try zone.disk.writeWarmFile(dir, pool.id, id, encoded.bytes);
        }
    }
    const a = state.budget.allocator();
    const meta = try warmMetaFromRecord(a, id, rec, encoded.bytes.len, encoded.sha256);
    errdefer meta.deinit(a);
    var ctx_sid: ?[]u8 = null;
    var ctx_dim: u16 = 0;
    if (pool.context.space_id == null) if (rec.memory.context_embedding) |ctx| {
        ctx_sid = try a.dupe(u8, ctx.space_id);
        ctx_dim = @intCast(ctx.values.len);
    };
    errdefer if (ctx_sid) |s| a.free(s);
    try pool.zone.warm.ensureUnusedCapacity(a, 1);
    return .{ .pool = pool, .meta = meta, .demoted_at_us = demoted_at_us, .context_space_id = ctx_sid, .context_dim = ctx_dim };
}

pub fn applyZoneWarmRestore(state: *State, change: *ZoneWarmRestoreChange) void {
    const a = state.budget.allocator();
    const id = change.meta.memory_id;
    const was_hot = change.pool.remove(state.budget, id);
    const was_warm = change.pool.zone.removeWarm(state.budget, id);
    _ = change.pool.zone.removeCold(state.budget, id);
    if (!was_hot and !was_warm) state.record_count += 1;
    change.pool.zone.warm.putAssumeCapacity(id, change.meta);
    change.meta.tags = &.{};
    if (change.context_space_id) |sid| {
        if (change.pool.context.space_id == null) {
            change.pool.context.space_id = sid;
            change.pool.context.dim = change.context_dim;
        } else a.free(sid);
        change.context_space_id = null;
    }
    if (change.demoted_at_us > 0) {
        const prev = change.pool.zone.last_demote_us orelse 0;
        change.pool.zone.last_demote_us = @max(prev, change.demoted_at_us);
    }
}

pub fn abortZoneWarmRestore(b: *Budget, change: *ZoneWarmRestoreChange) void {
    const a = b.allocator();
    change.meta.deinit(a);
    change.meta.tags = &.{};
    if (change.context_space_id) |sid| a.free(sid);
    change.context_space_id = null;
}

pub fn prepareZoneColdRestore(
    state: *State,
    pool: *Pool,
    id: u64,
    tags: []const []const u8,
    occurred_at_us: u64,
    sha: [32]u8,
    cold_peers: []const []const u8,
    demoted_at_us: u64,
) !ZoneColdRestoreChange {
    const a = state.budget.allocator();
    const stub = try zone.makeColdStub(a, id, tags, occurred_at_us, sha, cold_peers);
    errdefer stub.deinit(a);
    try pool.zone.cold.ensureUnusedCapacity(a, 1);
    return .{ .pool = pool, .stub = stub, .demoted_at_us = demoted_at_us };
}

pub fn applyZoneColdRestore(state: *State, change: *ZoneColdRestoreChange) void {
    const id = change.stub.memory_id;
    if (change.pool.remove(state.budget, id) or change.pool.zone.removeWarm(state.budget, id)) {
        state.record_count -= 1;
    }
    _ = change.pool.zone.removeCold(state.budget, id);
    change.pool.zone.cold.putAssumeCapacity(id, change.stub);
    change.stub.tags = &.{};
    change.stub.cold_peers = &.{};
    if (change.demoted_at_us > 0) {
        const prev = change.pool.zone.last_demote_us orelse 0;
        change.pool.zone.last_demote_us = @max(prev, change.demoted_at_us);
    }
}

pub fn abortZoneColdRestore(b: *Budget, change: *ZoneColdRestoreChange) void {
    change.stub.deinit(b.allocator());
    change.stub.tags = &.{};
    change.stub.cold_peers = &.{};
}

fn warmMetaFromRecord(a: std.mem.Allocator, id: u64, rec: record.Canonical, stored_bytes: u64, sha: [32]u8) !zone.WarmMeta {
    return zone.makeWarmMeta(
        a,
        id,
        rec.memory.tags,
        rec.occurred_at_us,
        rec.memory.retention.pinned,
        rec.memory.retention.expires_at_us,
        rec.memory.context_embedding != null,
        stored_bytes,
        sha,
    );
}

fn freeWarmList(a: std.mem.Allocator, list: *std.ArrayList(zone.WarmMeta)) void {
    for (list.items) |meta| meta.deinit(a);
    list.deinit(a);
}

fn freeColdList(a: std.mem.Allocator, list: *std.ArrayList(zone.ColdStub)) void {
    for (list.items) |stub| stub.deinit(a);
    list.deinit(a);
}
