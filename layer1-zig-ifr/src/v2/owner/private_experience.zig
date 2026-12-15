//! Private pool-incarnation, durable session, and outbox operations.
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Request = @import("../protocol/request.zig").Request;
const response = @import("../protocol/response.zig");
const payload = @import("../protocol/payload.zig");
const json = @import("../protocol/json.zig");
const values = @import("values.zig");
const Node = @import("../store/node.zig").Node;
const record = @import("../record.zig");
const attention = @import("../telemetry/attention.zig");
const time = @import("../../platform/time.zig");

const RecentMemory = struct {
    memory_id: []const u8,
    created_at_us: u64,
    embedding: record.Embedding,
};

pub fn execute(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !?response.Response {
    if (std.mem.eql(u8, req.envelope.operation, "internal.pool.inspect")) return try poolInspect(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.session.recent")) return try sessionRecent(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.memory.recent")) return try memoryRecent(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.outbox.scan")) return try outboxScan(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.outbox.ack")) return try outboxAck(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "experience.replicate")) return try experienceReplicate(self, req, a, deadline);
    return null;
}

fn poolInspect(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const pool = self.registry.pools.get(req.envelope.pool_id.?) orelse return error.PoolNotFound;
    const result = try values.owned(a, .{
        .pool_id = pool.id,
        .vector_space = pool.descriptor.vector_space,
        .capacity = pool.descriptor.capacity,
        .pool_incarnation = pool.incarnation,
    });
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn sessionRecent(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try json.typed(payload.SessionRecent, a, req.envelope.payload);
    try input.validate();
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const pool = self.registry.pools.get(req.envelope.pool_id.?) orelse return error.PoolNotFound;
    const recent = try pool.occurrences.recentCopy(a, input.session, input.limit);
    const result = try values.owned(a, .{
        .pool_id = pool.id,
        .pool_incarnation = pool.incarnation,
        .session = input.session,
        .session_head = pool.occurrences.headSeq(input.session),
        .recent = recent,
    });
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn outboxScan(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try json.typed(payload.OutboxScan, a, req.envelope.payload);
    try input.validate();
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const page = try self.registry.outbox.scan(a, input.after_seq, input.limit, input.local_only);
    const result = try values.owned(a, page);
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn experienceReplicate(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try json.typed(payload.ExperienceReplicate, a, req.envelope.payload);
    try input.validate();
    const identity = try @import("mutation.zig").admitExperienceReplicate(self, req, input, a, deadline);
    if (req.envelope.durability != .accepted) {
        @import("../storage/control.zig").wait(self.journal, identity.sequence, deadline) catch {
            var failed = @import("failure.zig").response(req.envelope.request_id, error.DurabilityUnconfirmed);
            const receipts = try a.alloc(response.Receipt, 1);
            receipts[0] = try identity.wire(a, self.journal.status(identity));
            failed.receipts = receipts;
            return failed;
        };
    }
    const state = self.journal.status(identity);
    const receipts = try a.alloc(response.Receipt, 1);
    receipts[0] = try identity.wire(a, state);
    if (state == .failed) {
        var failed = @import("failure.zig").response(req.envelope.request_id, error.DurabilityFailed);
        failed.receipts = receipts;
        return failed;
    }
    const result = try @import("experience_prepare.zig").experienceOutcomeFor(
        self,
        req.envelope.operation,
        req.envelope.pool_id.?,
        input.asPut(),
        receipts[0].operation_id,
        a,
        deadline,
    );
    return .{ .request_id = req.envelope.request_id, .status = if (state == .committed) .committed else .accepted, .receipts = receipts, .result = result };
}

fn outboxAck(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try json.typed(payload.OutboxAck, a, req.envelope.payload);
    const identity = try @import("mutation.zig").admitOutboxAck(self, req, input.up_to_seq, a, deadline);
    if (req.envelope.durability != .accepted) {
        @import("../storage/control.zig").wait(self.journal, identity.sequence, deadline) catch {
            var failed = @import("failure.zig").response(req.envelope.request_id, error.DurabilityUnconfirmed);
            const receipts = try a.alloc(response.Receipt, 1);
            receipts[0] = try identity.wire(a, self.journal.status(identity));
            failed.receipts = receipts;
            return failed;
        };
    }
    const state = self.journal.status(identity);
    const receipts = try a.alloc(response.Receipt, 1);
    receipts[0] = try identity.wire(a, state);
    if (state == .failed) {
        var failed = @import("failure.zig").response(req.envelope.request_id, error.DurabilityFailed);
        failed.receipts = receipts;
        return failed;
    }
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const result = try values.owned(a, .{
        .operation = "internal.outbox.ack",
        .operation_id = receipts[0].operation_id,
        .acked_seq = self.registry.outbox.acked_seq,
        .pending = self.registry.outbox.pending(),
    });
    return .{ .request_id = req.envelope.request_id, .status = if (state == .committed) .committed else .accepted, .receipts = receipts, .result = result };
}

fn memoryRecent(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try json.typed(payload.MemoryRecent, a, req.envelope.payload);
    try input.validate();
    const now = time.micros();
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const pool = self.registry.pools.get(req.envelope.pool_id.?) orelse return error.PoolNotFound;
    var best: [256]*const Node = undefined;
    var count: usize = 0;
    var examined: usize = 0;
    var records = pool.records.valueIterator();
    while (records.next()) |entry| {
        if (examined % 64 == 0) try time.check(deadline);
        examined += 1;
        const node = entry.*;
        if (attention.expired(node.record.memory.retention, now)) continue;
        offerRecent(&best, &count, input.limit, node);
    }
    const out = try a.alloc(RecentMemory, count);
    for (0..count) |i| {
        const node = best[count - 1 - i];
        out[i] = .{
            .memory_id = node.record.memory.memory_id,
            .created_at_us = node.record.created_at_us,
            .embedding = node.record.memory.embedding,
        };
    }
    const result = try values.owned(a, .{ .memories = out });
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn newer(left: *const Node, right: *const Node) bool {
    if (left.record.created_at_us != right.record.created_at_us) {
        return left.record.created_at_us > right.record.created_at_us;
    }
    return left.id > right.id;
}

fn offerRecent(best: *[256]*const Node, count: *usize, limit: usize, node: *const Node) void {
    var index = count.*;
    if (index == limit) {
        if (!newer(node, best[index - 1])) return;
        index -= 1;
    } else count.* += 1;
    while (index > 0 and newer(node, best[index - 1])) : (index -= 1) best[index] = best[index - 1];
    best[index] = node;
}
