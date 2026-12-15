//! Atomic experience, session-restore, and outbox transaction staging helpers.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
const State = @import("state.zig").Registry;
const Pool = @import("pool.zig").Pool;
const Node = @import("node.zig").Node;
const occ = @import("occurrence.zig");
const ob = @import("outbox.zig");
const lex = @import("lexical.zig");
const zone = @import("zone.zig");
const payload = @import("../protocol/payload.zig");

pub const ExperienceChange = struct {
    pool: *Pool,
    nodes: [4]?*Node = @splat(null),
    node_count: usize = 0,
    lexical: lex.PreparedBatch = .{},
    occurrence: occ.PreparedAppend = .{},
    outbox: ob.PreparedPush = .{},
};

pub const SessionRestoreChange = struct {
    pool: *Pool,
    session: occ.PreparedSession = .{},
};

pub const OutboxMetaChange = struct {
    acked_seq: u64,
    next_seq: u64,
};

pub fn prepareExperience(
    state: *State,
    pool: *Pool,
    bodies: []const []const u8,
    session: payload.Session,
    occ_item: occ.Occurrence,
    outbox_item: ob.Entry,
) !ExperienceChange {
    if (bodies.len == 0 or bodies.len > 4) return error.InvalidPayload;
    const budget = state.budget;
    var nodes: [4]?*Node = @splat(null);
    var ptrs: [4]*Node = undefined;
    var built: usize = 0;
    errdefer for (nodes[0..built]) |slot| if (slot) |node| node.release();
    var new_count: usize = 0;
    for (bodies, 0..) |body, idx| {
        const node = try Node.create(budget, body);
        nodes[idx] = node;
        ptrs[idx] = node;
        built = idx + 1;
        try pool.descriptor.vector_space.validateVector(node.record.memory.embedding);
        if (!pool.records.contains(node.id)) new_count += 1;
    }
    if (pool.records.count() + new_count > pool.descriptor.capacity) return error.Capacity;
    try validateContextBatch(pool, ptrs[0..bodies.len]);
    try pool.records.ensureUnusedCapacity(budget.allocator(), @intCast(new_count));
    try pool.contents.ensureUnusedCapacity(budget.allocator(), @intCast(bodies.len));
    var lex_prep = try pool.lexical.prepareBatch(budget, ptrs[0..bodies.len], bodies.len - new_count);
    errdefer lex_prep.abort(budget);
    var occ_prep = try pool.occurrences.prepareAppend(budget, session, occ_item);
    errdefer occ_prep.abort(budget);
    const outbox_prep = try state.outbox.preparePush(budget, outbox_item);
    return .{
        .pool = pool,
        .nodes = nodes,
        .node_count = bodies.len,
        .lexical = lex_prep,
        .occurrence = occ_prep,
        .outbox = outbox_prep,
    };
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

pub fn applyExperience(state: *State, change: *ExperienceChange) void {
    for (change.nodes[0..change.node_count], 0..) |slot, idx| {
        const node = slot.?;
        const was_hot = change.pool.records.contains(node.id);
        const was_warm = change.pool.zone.removeWarm(state.budget, node.id);
        _ = change.pool.zone.removeCold(state.budget, node.id);
        if (was_warm) if (state.data_dir) |dir| zone.disk.removeWarmFile(dir, change.pool.id, node.id);
        if (!was_hot and !was_warm) state.record_count += 1;
        change.pool.replace(state.budget, node, &change.lexical.docs[idx]);
    }
    change.lexical.count = 0;
    change.pool.occurrences.applyAppend(state.budget, &change.occurrence);
    state.outbox.applyPush(state.budget, &change.outbox);
}

pub fn abortExperience(budget: *Budget, change: *ExperienceChange) void {
    change.lexical.abort(budget);
    for (change.nodes[0..change.node_count]) |slot| {
        if (slot) |node| node.release();
    }
    change.occurrence.abort(budget);
    change.outbox.abort(budget);
}

pub fn prepareIncarnationKey(state: *State, pool_id: []const u8) !?[]u8 {
    if (state.pool_incarnations.contains(pool_id)) return null;
    const a = state.budget.allocator();
    const key = try a.dupe(u8, pool_id);
    errdefer a.free(key);
    try state.pool_incarnations.ensureUnusedCapacity(a, 1);
    return key;
}

pub fn applyIncarnation(state: *State, key: ?[]u8, pool_id: []const u8, incarnation: u64) void {
    if (state.pool_incarnations.getPtr(pool_id)) |slot| {
        if (incarnation > slot.*) slot.* = incarnation;
        if (key) |owned| state.budget.allocator().free(owned);
        return;
    }
    if (key) |owned| state.pool_incarnations.putAssumeCapacity(owned, incarnation);
}
