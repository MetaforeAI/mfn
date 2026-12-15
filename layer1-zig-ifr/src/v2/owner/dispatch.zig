const std = @import("std");
const Engine = @import("engine.zig").Engine;
const request = @import("../protocol/request.zig");
const response = @import("../protocol/response.zig");
const time = @import("../../platform/time.zig");
pub const Reply = struct { bytes: []u8, deadline: i128 };

pub fn execute(self: *Engine, a: std.mem.Allocator, bytes: []const u8, first_byte_ns: i128) !Reply {
    const provisional = first_byte_ns + 5 * std.time.ns_per_s;
    try @import("lifecycle.zig").enter(self, provisional);
    defer @import("lifecycle.zig").leave(self);
    const in_use = self.cpu.fetchAdd(1, .acq_rel);
    defer _ = self.cpu.fetchSub(1, .release);
    if (in_use >= 4) return error.Overloaded;
    var arena = std.heap.ArenaAllocator.init(self.allocator);
    defer arena.deinit();
    const allocator = arena.allocator();
    const decoded = try request.decode(allocator, bytes, time.micros());
    return switch (decoded) {
        .rejection => |rejection| .{ .bytes = try response.encode(a, rejection.response(), rejection.request_id), .deadline = provisional },
        .request => |req| try executeTyped(self, a, allocator, req, first_byte_ns),
    };
}

fn executeTyped(self: *Engine, a: std.mem.Allocator, arena: std.mem.Allocator, req: request.Request, first_byte: i128) !Reply {
    const deadline = req.deadline(first_byte);
    const result = dispatch(self, req, arena, deadline) catch |err| blk: {
        if (err == error.CorruptStorage or err == error.UnsupportedStorage or err == error.OutdatedStoreFormat or err == error.NotFound) self.journal.disk.failure.store(true, .release);
        break :blk @import("failure.zig").response(req.envelope.request_id, err);
    };
    return .{ .bytes = try response.encode(a, result, req.envelope.request_id), .deadline = deadline };
}

fn dispatch(self: *Engine, req: request.Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    try time.check(deadline);
    if (try @import("private_lifecycle.zig").execute(self, req, a, deadline)) |result| return result;
    if (@import("../protocol/action.zig").mutation(std.meta.activeTag(req.action))) return mutation(self, req, a, deadline);
    if (try @import("controls.zig").execute(self, req, a, deadline)) |result| return result;
    const result = try @import("reads.zig").execute(self, req, a, deadline);
    try time.check(deadline);
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn mutation(self: *Engine, req: request.Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const identity = try @import("mutation.zig").admit(self, req, a, deadline);
    if (req.envelope.durability != .accepted) {
        @import("../storage/control.zig").wait(self.journal, identity.sequence, deadline) catch {
            var result = @import("failure.zig").response(req.envelope.request_id, error.DurabilityUnconfirmed);
            const receipts = try a.alloc(response.Receipt, 1);
            receipts[0] = try identity.wire(a, self.journal.status(identity));
            result.receipts = receipts;
            return result;
        };
    }
    const state = self.journal.status(identity);
    const receipts = try a.alloc(response.Receipt, 1);
    receipts[0] = try identity.wire(a, state);
    var result: response.Response = .{ .request_id = req.envelope.request_id, .status = if (state == .committed) .committed else .accepted, .receipts = receipts };
    if (state == .failed) {
        result = @import("failure.zig").response(req.envelope.request_id, error.DurabilityFailed);
        result.receipts = receipts;
    } else result.result = try mutationResult(self, req, receipts[0].operation_id, a, deadline);
    return result;
}

fn mutationResult(self: *Engine, req: request.Request, op_id: []const u8, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    if (req.action == .@"experience.put") return @import("experience_prepare.zig").experienceOutcome(self, req, op_id, a, deadline);
    if (req.action == .@"pool.put" or req.action == .@"pool.delete") {
        try self.registry.mutex.lockUntil(deadline);
        defer self.registry.mutex.unlock();
        const inc = self.registry.currentIncarnation(req.envelope.pool_id.?);
        return @import("values.zig").owned(a, .{
            .operation = req.envelope.operation,
            .pool_id = req.envelope.pool_id,
            .operation_id = op_id,
            .memory_id = std.json.Value.null,
            .pool_incarnation = inc,
        });
    }
    return @import("values.zig").owned(a, .{
        .operation = req.envelope.operation,
        .pool_id = req.envelope.pool_id,
        .operation_id = op_id,
        .memory_id = if (req.envelope.payload.object.get("memory_id")) |id| id else std.json.Value.null,
    });
}
