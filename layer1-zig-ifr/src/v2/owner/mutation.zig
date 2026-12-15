const std = @import("std");
const Engine = @import("engine.zig").Engine;
const req = @import("../protocol/request.zig");
const effect = @import("effect.zig");
const Identity = @import("../storage/identity.zig").Identity;
const exp_prep = @import("experience_prepare.zig");

pub fn admit(self: *Engine, request: req.Request, a: std.mem.Allocator, deadline: i128) !Identity {
    const operation = try @import("../storage/uuid.zig").parse(request.envelope.operation_id.?, true);
    const intent = try @import("../protocol/normalized.zig").layerIntent(a, request);
    const hash = try @import("../intent.zig").hash(a, intent);
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    try checkOpen(self, deadline);
    const prepared = try self.journal.probe(operation, hash, deadline);
    if (prepared.duplicate) return prepared.identity;
    var tx = try self.registry.begin(deadline);
    defer tx.deinit();
    const item = try prepare(self, request, a, prepared.identity, deadline);
    try @import("apply.zig").prepare(&tx, item, a);
    try @import("internal.zig").commit(self, prepared.identity, hash, item, &tx, a, deadline);
    return prepared.identity;
}

pub fn admitOutboxAck(self: *Engine, request: req.Request, up_to_seq: u64, a: std.mem.Allocator, deadline: i128) !Identity {
    const operation = try @import("../storage/uuid.zig").parse(request.envelope.operation_id.?, true);
    const hash = try @import("internal.zig").hash(a, .{ .operation = @as([]const u8, "internal.outbox.ack"), .pool_id = @as(?[]const u8, null), .payload = .{ .up_to_seq = up_to_seq } });
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    try checkOpen(self, deadline);
    const prepared = try self.journal.probe(operation, hash, deadline);
    if (prepared.duplicate) return prepared.identity;
    var tx = try self.registry.begin(deadline);
    defer tx.deinit();
    try @import("../../platform/time.zig").check(deadline);
    if (up_to_seq > self.registry.outbox.lastAssigned()) return error.InvalidPayload;
    const item: effect.Effect = .{ .outbox_ack = .{ .up_to_seq = up_to_seq } };
    try @import("apply.zig").prepare(&tx, item, a);
    try @import("internal.zig").commit(self, prepared.identity, hash, item, &tx, a, deadline);
    return prepared.identity;
}

pub fn admitExperienceReplicate(
    self: *Engine,
    request: req.Request,
    input: @import("../protocol/payload.zig").ExperienceReplicate,
    a: std.mem.Allocator,
    deadline: i128,
) !Identity {
    const operation = try @import("../storage/uuid.zig").parse(request.envelope.operation_id.?, true);
    const hash = try @import("internal.zig").hash(a, .{
        .operation = @as([]const u8, "experience.replicate"),
        .pool_id = request.envelope.pool_id,
        .payload = input,
    });
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    try checkOpen(self, deadline);
    const prepared = try self.journal.probe(operation, hash, deadline);
    if (prepared.duplicate) return prepared.identity;
    var tx = try self.registry.begin(deadline);
    defer tx.deinit();
    try @import("../../platform/time.zig").check(deadline);
    const item = try exp_prep.prepareExperienceReplicated(self, request.envelope.pool_id.?, input, a, prepared.identity);
    try @import("apply.zig").prepare(&tx, item, a);
    try @import("internal.zig").commit(self, prepared.identity, hash, item, &tx, a, deadline);
    return prepared.identity;
}

fn checkOpen(self: *Engine, deadline: i128) !void {
    try self.lifecycle.lockUntil(deadline);
    const closing = self.closing;
    self.lifecycle.unlock();
    if (closing) return error.Closed;
}

fn prepare(self: *Engine, request: req.Request, a: std.mem.Allocator, identity: Identity, deadline: i128) !effect.Effect {
    try @import("../../platform/time.zig").check(deadline);
    const pool_id = request.envelope.pool_id.?;
    return switch (request.action) {
        .@"pool.put" => |pool| .{ .pool_put = .{
            .pool_id = pool_id,
            .descriptor = .{ .capacity = pool.capacity, .vector_space = pool.vector_space orelse @import("../vectors.zig").default_space },
            .incarnation = self.registry.nextIncarnation(pool_id),
        } },
        .@"pool.delete" => .{ .pool_delete = .{ .pool_id = pool_id, .incarnation = self.registry.nextIncarnation(pool_id) } },
        .@"memory.delete" => |memory| .{ .memory_delete = .{ .pool_id = pool_id, .memory_id = memory.memory_id } },
        .@"memory.put" => |memory| prepareMemoryPut(self, pool_id, memory, a, identity),
        .@"experience.put" => |exp| exp_prep.prepareExperience(self, pool_id, exp, a, identity),
        else => error.UnsupportedOperation,
    };
}

fn prepareMemoryPut(self: *Engine, pool_id: []const u8, memory: @import("../protocol/payload.zig").Put, a: std.mem.Allocator, identity: Identity) !effect.Effect {
    const pool = self.registry.pools.get(pool_id) orelse return error.PoolNotFound;
    const id = try @import("../record.zig").positive(memory.memory_id);
    const prev = try loadExistingRecord(self, pool, id, a);
    if (prev) |rec| try exp_prep.checkImmutable(rec, memory);
    const bytes = try @import("../store/resolve.zig").withPrevious(a, memory, pool.descriptor, try identity.origin(a), @import("../../platform/time.zig").micros(), prev);
    const parsed = try @import("../protocol/json.zig").parse(a, bytes);
    return .{ .memory_put = .{ .pool_id = pool_id, .record = try @import("../protocol/json.zig").typed(@import("../record.zig").Canonical, a, parsed.value) } };
}

fn loadExistingRecord(self: *Engine, pool: *const @import("../store/pool.zig").Pool, id: u64, a: std.mem.Allocator) !?@import("../record.zig").Canonical {
    if (pool.records.get(id)) |node| return node.record;
    const meta = pool.zone.warm.get(id) orelse return null;
    const dir = self.registry.data_dir orelse return error.CorruptStorage;
    return try @import("../store/zone_disk.zig").loadWarmRecord(a, dir, pool.id, id, meta.payload_sha256);
}
