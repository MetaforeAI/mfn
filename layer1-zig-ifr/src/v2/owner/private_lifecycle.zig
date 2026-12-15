//! Private conditional expiry bridge, never public SDK dispatch.
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Request = @import("../protocol/request.zig").Request;
const response = @import("../protocol/response.zig");
const values = @import("values.zig");

pub fn execute(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !?response.Response {
    if (try @import("zone_ops.zig").execute(self, req, a, deadline)) |result| return result;
    if (try @import("private_experience.zig").execute(self, req, a, deadline)) |result| return result;
    if (std.mem.eql(u8, req.envelope.operation, "internal.memory.inspect")) return try inspect(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.memory.expire")) return try expire(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.memory.search")) return try search(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.memory.nearest")) return try nearest(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.memory.nearest_context")) return try nearestContext(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.memory.lexical")) return try lexical(self, req, a, deadline);
    return null;
}

fn search(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try @import("../protocol/json.zig").typed(@import("../protocol/payload.zig").Search, a, req.envelope.payload);
    const found = try self.registry.search(req.envelope.pool_id.?, input, deadline);
    const result = try @import("reads.zig").wire(a, found);
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

/// Recall by pattern; hits carry no telemetry because nothing is offered to it.
fn nearest(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try @import("../protocol/json.zig").typed(@import("../protocol/private.zig").Nearest, a, req.envelope.payload);
    const found = try self.registry.nearest(req.envelope.pool_id.?, input, deadline);
    const Hit = struct { memory_id: []const u8, score: f64 };
    const hits = try a.alloc(Hit, found.count);
    for (hits, found.hits[0..found.count]) |*hit, item| hit.* = .{ .memory_id = try std.fmt.allocPrint(a, "{d}", .{item.memory_id}), .score = item.score };
    const result = try values.owned(a, .{ .hits = hits, .records_examined = found.records_examined });
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

/// Contextual cosine recall over derived f16 context vectors; read-only without telemetry.
fn nearestContext(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try @import("../protocol/json.zig").typed(@import("../protocol/private.zig").NearestContext, a, req.envelope.payload);
    const found = try self.registry.nearestContext(req.envelope.pool_id.?, input, deadline);
    const Hit = struct { memory_id: []const u8, score: f64 };
    const hits = try a.alloc(Hit, found.count);
    for (hits, found.hits[0..found.count]) |*hit, item| hit.* = .{ .memory_id = try std.fmt.allocPrint(a, "{d}", .{item.memory_id}), .score = item.score };
    const result = try values.owned(a, .{ .hits = hits, .records_examined = found.records_examined });
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

/// Hybrid exact + identifier + BM25 recall; read-only without mutating telemetry.
fn lexical(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try @import("../protocol/json.zig").typed(@import("../protocol/private.zig").Lexical, a, req.envelope.payload);
    const found = try self.registry.lexical(a, req.envelope.pool_id.?, input, deadline);
    const ExactHit = struct { memory_id: []const u8, score: f64 };
    const LexHit = struct { memory_id: []const u8, score: f64, bm25: f64, coverage: f64, id_matches: u32, term_matches: u32 };
    const exact_hits = try a.alloc(ExactHit, found.exact.count);
    for (exact_hits, found.exact.hits[0..found.exact.count]) |*hit, item| {
        hit.* = .{ .memory_id = try std.fmt.allocPrint(a, "{d}", .{item.memory_id}), .score = item.score };
    }
    const hits = try a.alloc(LexHit, found.lexical.count);
    for (hits, found.lexical.hits[0..found.lexical.count]) |*hit, item| {
        hit.* = .{
            .memory_id = try std.fmt.allocPrint(a, "{d}", .{item.memory_id}),
            .score = item.score,
            .bm25 = item.bm25,
            .coverage = item.coverage,
            .id_matches = item.id_matches,
            .term_matches = item.term_matches,
        };
    }
    const result = try values.owned(a, .{ .exact_hits = exact_hits, .hits = hits, .records_examined = found.records_examined });
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn inspect(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const id = try @import("../record.zig").positive(req.action.@"memory.peek".memory_id);
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const pool = self.registry.pools.get(req.envelope.pool_id.?) orelse return error.PoolNotFound;
    const record = if (pool.records.get(id)) |node| node.record else blk: {
        const meta = pool.zone.warm.get(id) orelse return error.MemoryNotFound;
        const dir = self.registry.data_dir orelse return error.CorruptStorage;
        break :blk try @import("../store/zone_disk.zig").loadWarmRecord(a, dir, pool.id, id, meta.payload_sha256);
    };
    const origin = try @import("../storage/identity.zig").Identity.from(record.provenance.receipt);
    const result = try values.owned(a, .{ .format_version = @as(u8, 1), .kind = "memory", .pool_id = pool.id, .memory_id = record.memory.memory_id, .content_revision = record.content_revision, .provenance = record.provenance, .retention = record.memory.retention, .durability = self.journal.status(origin) });
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn expire(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const payload = try @import("../protocol/json.zig").typed(@import("../protocol/private.zig").Expire, a, req.envelope.payload);
    const operation = try @import("../storage/uuid.zig").parse(req.envelope.operation_id.?, true);
    const admission = try self.admitExpiry(payload.candidate, operation, @import("../../platform/time.zig").micros(), deadline);
    const ticket = switch (admission) {
        .admitted => |ticket| ticket,
        .stale => return reject(req, "stale", &.{}),
        .not_due => return reject(req, "not_due", &.{}),
    };
    if (req.envelope.durability != .accepted) {
        @import("../storage/control.zig").wait(self.journal, ticket.receipt.sequence, deadline) catch {};
    }
    const state = self.journal.status(ticket.receipt);
    const receipts = try a.alloc(response.Receipt, 1);
    receipts[0] = try ticket.receipt.wire(a, state);
    const applied = if (state == .committed) self.completeExpiry(ticket, deadline) catch return reject(req, "completion_unconfirmed", receipts) else false;
    const status: response.Status = if (state == .committed) .committed else if (state == .accepted) (if (req.envelope.durability == .accepted) .accepted else .pending) else return reject(req, "completion_unconfirmed", receipts);
    return .{ .request_id = req.envelope.request_id, .status = status, .receipts = receipts, .result = try values.owned(a, .{ .memory_id = payload.candidate.memory_id, .applied = applied }) };
}

fn reject(req: Request, code: []const u8, receipts: []const response.Receipt) response.Response {
    return .{ .request_id = req.envelope.request_id, .status = .@"error", .receipts = receipts, .@"error" = .{ .code = code, .message = code, .retryable = std.mem.eql(u8, code, "completion_unconfirmed") } };
}
