//! Immutability checks (D2.1) and atomic experience admission/response helpers (D2.3).
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Request = @import("../protocol/request.zig").Request;
const payload = @import("../protocol/payload.zig");
const model = @import("../record.zig");
const effect = @import("effect.zig");
const Identity = @import("../storage/identity.zig").Identity;
const values = @import("values.zig");

/// Reject differing content or embedding bits under an existing memory_id (D2.1).
pub fn checkImmutable(old: model.Canonical, incoming: payload.Put) !void {
    if (!std.mem.eql(u8, old.memory.content, incoming.content)) return error.Conflict;
    const emb = incoming.embedding orelse return error.MissingVector;
    const prev = old.memory.embedding;
    if (!std.mem.eql(u8, prev.space_id, emb.space_id) or prev.values.len != emb.values.len) return error.Conflict;
    for (prev.values, emb.values) |a_val, b_val| {
        if (@as(u32, @bitCast(a_val)) != @as(u32, @bitCast(b_val))) return error.Conflict;
    }
    try checkContextImmutable(old.memory.context_embedding, incoming.context_embedding);
}

fn checkContextImmutable(old_opt: ?model.Embedding, new_opt: ?model.Embedding) !void {
    const prev = old_opt orelse return if (new_opt != null) error.Conflict else {};
    const emb = new_opt orelse return error.Conflict;
    if (!std.mem.eql(u8, prev.space_id, emb.space_id) or prev.values.len != emb.values.len) return error.Conflict;
    var exact = true;
    for (prev.values, emb.values) |a_val, b_val| {
        if (@as(u32, @bitCast(a_val)) != @as(u32, @bitCast(b_val))) {
            exact = false;
            break;
        }
    }
    if (exact) return;
    const norm_b = @import("../vectors.zig").norm(emb.values) catch return error.InvalidVector;
    for (prev.values, emb.values) |a_val, b_val| {
        const a_h: f16 = @floatCast(a_val);
        const b_unit: f32 = @floatCast(@as(f64, b_val) / norm_b);
        const b_h: f16 = @floatCast(b_unit);
        if (@as(u16, @bitCast(a_h)) != @as(u16, @bitCast(b_h))) return error.Conflict;
    }
}

pub fn prepareExperience(self: *Engine, pool_id: []const u8, input: payload.ExperiencePut, a: std.mem.Allocator, identity: Identity) !effect.Effect {
    return prepareExperienceWithOrigin(self, pool_id, input, null, null, a, identity);
}

pub fn prepareExperienceReplicated(self: *Engine, pool_id: []const u8, input: payload.ExperienceReplicate, a: std.mem.Allocator, identity: Identity) !effect.Effect {
    return prepareExperienceWithOrigin(self, pool_id, input.asPut(), input.origin_node_id, input.origin_seq, a, identity);
}

fn prepareExperienceWithOrigin(
    self: *Engine,
    pool_id: []const u8,
    input: payload.ExperiencePut,
    origin_node_id: ?[]const u8,
    origin_seq: ?u64,
    a: std.mem.Allocator,
    identity: Identity,
) !effect.Effect {
    const pool = self.registry.pools.get(pool_id) orelse return error.PoolNotFound;
    if (input.pool_incarnation) |expected| if (pool.incarnation != expected) return error.Conflict;
    try preflightRecords(self.registry.data_dir, pool, input.memories, origin_node_id != null, a);
    if (self.registry.outbox.isFull()) return error.Overloaded;
    const now_us = @import("../../platform/time.zig").micros();
    const origin = try identity.origin(a);
    const previous = try pool.occurrences.resolvePrevious(&pool.records, input.session, input.predecessor_memory_id, input.memories, now_us, a);
    const records = try resolveRecords(self.registry.data_dir, pool, input.memories, origin, now_us, input.occurred_at_us, input.session, a);
    return .{ .experience_put = .{
        .pool_id = pool_id,
        .pool_incarnation = pool.incarnation,
        .experience_id = input.experience_id orelse origin.operation_id,
        .operation_id = origin.operation_id,
        .intent_hash = input.intent_hash,
        .origin_node_id = origin_node_id,
        .origin_seq = origin_seq,
        .session = input.session,
        .occurred_at_us = input.occurred_at_us,
        .predecessor_memory_id = input.predecessor_memory_id,
        .session_head = pool.occurrences.headSeq(input.session) + 1,
        .outbox_seq = self.registry.outbox.next_seq,
        .previous = previous,
        .records = records,
    } };
}

fn checkPrimaryVector(space: @import("../vectors.zig").Space, emb: model.Embedding, replicate: bool) !void {
    if (replicate and (!std.mem.eql(u8, space.id, emb.space_id) or emb.values.len != space.dimensions)) {
        return error.EmbedderMismatch;
    }
    try space.validateVector(emb);
}

fn preflightRecords(data_dir: ?@import("../storage/io.zig").Dir, pool: *@import("../store/pool.zig").Pool, memories: []const payload.Put, replicate: bool, a: std.mem.Allocator) !void {
    var new_count: usize = 0;
    var ctx_space: ?[]const u8 = null;
    var ctx_dim: usize = 0;
    for (memories) |item| {
        const emb = item.embedding orelse return error.MissingVector;
        try checkPrimaryVector(pool.descriptor.vector_space, emb, replicate);
        if (item.context_embedding) |ctx| try checkBatchContext(pool, ctx, &ctx_space, &ctx_dim, replicate);
        const id = try model.positive(item.memory_id);
        if (try loadExisting(data_dir, pool, id, a)) |old_rec| {
            try checkImmutable(old_rec, item);
            if (!pool.records.contains(id)) new_count += 1;
        } else new_count += 1;
    }
    if (pool.records.count() + new_count > pool.descriptor.capacity) return error.Capacity;
}

fn loadExisting(data_dir: ?@import("../storage/io.zig").Dir, pool: *const @import("../store/pool.zig").Pool, id: u64, a: std.mem.Allocator) !?model.Canonical {
    if (pool.records.get(id)) |node| return node.record;
    const meta = pool.zone.warm.get(id) orelse return null;
    const dir = data_dir orelse return error.CorruptStorage;
    return try @import("../store/zone_disk.zig").loadWarmRecord(a, dir, pool.id, id, meta.payload_sha256);
}

fn checkBatchContext(pool: *@import("../store/pool.zig").Pool, ctx: model.Embedding, first_id: *?[]const u8, first_dim: *usize, replicate: bool) !void {
    const mismatch: anyerror = if (replicate) error.EmbedderMismatch else error.InvalidVector;
    if (pool.context.space_id) |sid| {
        if (!std.mem.eql(u8, sid, ctx.space_id) or ctx.values.len != pool.context.dim) return mismatch;
    }
    try pool.context.validateVector(ctx);
    if (first_id.*) |sid| {
        if (!std.mem.eql(u8, sid, ctx.space_id) or ctx.values.len != first_dim.*) return mismatch;
    } else {
        first_id.* = ctx.space_id;
        first_dim.* = ctx.values.len;
    }
}

fn resolveRecords(data_dir: ?@import("../storage/io.zig").Dir, pool: *@import("../store/pool.zig").Pool, memories: []const payload.Put, origin: model.ReceiptIdentity, now_us: u64, occurred_at_us: u64, session: payload.Session, a: std.mem.Allocator) ![]const model.Canonical {
    const out = try a.alloc(model.Canonical, memories.len);
    for (memories, 0..) |item, idx| {
        const id = try model.positive(item.memory_id);
        const old = try loadExisting(data_dir, pool, id, a);
        const bytes = try @import("../store/resolve.zig").withExperience(a, item, pool.descriptor, origin, now_us, occurred_at_us, session, old);
        const parsed = try @import("../protocol/json.zig").parse(a, bytes);
        out[idx] = try @import("../protocol/json.zig").typed(model.Canonical, a, parsed.value);
    }
    return out;
}

pub fn experienceOutcome(self: *Engine, req: Request, op_id: []const u8, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    return experienceOutcomeFor(self, req.envelope.operation, req.envelope.pool_id.?, req.action.@"experience.put", op_id, a, deadline);
}

pub fn experienceOutcomeFor(
    self: *Engine,
    operation: []const u8,
    pool_id: []const u8,
    input: payload.ExperiencePut,
    op_id: []const u8,
    a: std.mem.Allocator,
    deadline: i128,
) !std.json.Value {
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    if (self.registry.outbox.findByOperation(op_id)) |entry| {
        return values.owned(a, .{
            .operation = operation,
            .pool_id = entry.pool_id,
            .operation_id = op_id,
            .experience_id = entry.experience_id,
            .pool_incarnation = entry.pool_incarnation,
            .outbox_seq = entry.outbox_seq,
            .session_head = entry.session_head,
            .memory_ids = entry.memory_ids,
            .previous = entry.previous,
        });
    }
    return fallbackOutcome(self, operation, pool_id, input, op_id, a);
}

fn fallbackOutcome(self: *Engine, operation: []const u8, pool_id: []const u8, input: payload.ExperiencePut, op_id: []const u8, a: std.mem.Allocator) !std.json.Value {
    if (self.registry.pools.get(pool_id)) |pool| {
        if (pool.occurrences.findByOperation(op_id)) |occ_item| {
            return values.owned(a, .{
                .operation = operation,
                .pool_id = pool_id,
                .operation_id = op_id,
                .experience_id = occ_item.experience_id,
                .pool_incarnation = pool.incarnation,
                .outbox_seq = occ_item.outbox_seq,
                .session_head = occ_item.session_seq,
                .memory_ids = occ_item.memory_ids,
                .previous = occ_item.previous,
            });
        }
    }
    const ids = try a.alloc([]const u8, input.memories.len);
    for (input.memories, 0..) |item, idx| ids[idx] = item.memory_id;
    return values.owned(a, .{
        .operation = operation,
        .pool_id = pool_id,
        .operation_id = op_id,
        .experience_id = input.experience_id orelse op_id,
        .pool_incarnation = self.registry.currentIncarnation(pool_id),
        .outbox_seq = @as(u64, 0),
        .session_head = @as(u64, 0),
        .memory_ids = ids,
        .previous = @as([]const []const u8, &.{}),
    });
}
