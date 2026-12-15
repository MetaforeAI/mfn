const std = @import("std");
const Engine = @import("engine.zig").Engine;
const candidates = @import("expiry_candidates.zig");
const ids = @import("../storage/identity.zig");
const uuid = @import("../storage/uuid.zig");
pub const Ticket = struct { candidate: candidates.Value, receipt: ids.Identity };
pub const Admission = union(enum) { stale, not_due, admitted: Ticket };

pub fn admit(self: *Engine, candidate: candidates.Candidate, operation: uuid.Uuid, now: u64, deadline: i128) !Admission {
    try @import("lifecycle.zig").enter(self, deadline);
    defer @import("lifecycle.zig").leave(self);
    const value = try candidates.from(candidate);
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    try self.lifecycle.lockUntil(deadline);
    const closing = self.closing;
    self.lifecycle.unlock();
    if (closing) return error.Closed;
    var arena = std.heap.ArenaAllocator.init(self.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const normalized = try value.wire(a);
    const digest = try intent(a, normalized);
    const probe = try self.journal.probe(operation, digest, deadline);
    if (probe.duplicate) return .{ .admitted = .{ .candidate = value, .receipt = probe.identity } };
    var tx = try self.registry.begin(deadline);
    defer tx.deinit();
    if (!matches(self, candidate)) return .stale;
    if (now < candidate.expires_at_us) return .not_due;
    tx.change = .none; // Retain data/allocation until authenticated commitment.
    const effect: @import("effect.zig").Effect = .{ .memory_expire = .{ .candidate = normalized, .cutoff_us = candidate.expires_at_us } };
    try @import("internal.zig").commit(self, probe.identity, digest, effect, &tx, a, deadline);
    return .{ .admitted = .{ .candidate = value, .receipt = probe.identity } };
}

pub fn complete(self: *Engine, ticket: Ticket, deadline: i128) !bool {
    try @import("lifecycle.zig").enter(self, deadline);
    defer @import("lifecycle.zig").leave(self);
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    var arena = std.heap.ArenaAllocator.init(self.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const candidate = try ticket.candidate.wire(a);
    const probe = try self.journal.probe(ticket.receipt.operation, try intent(a, candidate), deadline);
    if (!probe.duplicate or !ids.equal(probe.identity, ticket.receipt) or self.journal.status(probe.identity) != .committed) return false;
    var tx = try self.registry.begin(deadline);
    defer tx.deinit();
    if (!matches(self, candidate)) return false;
    try @import("../store/lifecycle.zig").expiry(&tx, candidate, candidate.expires_at_us);
    tx.apply();
    return true;
}

fn intent(a: std.mem.Allocator, candidate: candidates.Candidate) ![32]u8 {
    return @import("internal.zig").hash(a, .{ .operation = "internal.memory.expire", .candidate = candidate });
}

fn matches(self: *Engine, candidate: candidates.Candidate) bool {
    const pool = self.registry.pools.get(candidate.pool_id) orelse return false;
    const id = @import("../record.zig").positive(candidate.memory_id) catch return false;
    if (pool.records.get(id)) |node| return @import("../store/lifecycle.zig").matches(node.record, candidate);
    const meta = pool.zone.warm.get(id) orelse return false;
    const dir = self.registry.data_dir orelse return false;
    var arena = std.heap.ArenaAllocator.init(self.allocator);
    defer arena.deinit();
    const rec = @import("../store/zone_disk.zig").loadWarmRecord(arena.allocator(), dir, pool.id, id, meta.payload_sha256) catch return false;
    return @import("../store/lifecycle.zig").matches(rec, candidate);
}
