const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Request = @import("../protocol/request.zig").Request;
const Response = @import("../protocol/response.zig").Response;
const values = @import("values.zig");

pub fn execute(self: *Engine, request: Request, a: std.mem.Allocator, deadline: i128) !?Response {
    const result = switch (request.action) {
        .@"operation.get" => |query| return try operation(self, request.envelope.request_id, query.operation_id, a, deadline),
        .@"admin.pause_writes" => try pause(self, true, a, deadline),
        .@"admin.resume_writes" => try pause(self, false, a, deadline),
        .@"admin.flush" => try values.owned(a, @import("../storage/view.zig").Boundary{ .store_generation = &@import("../storage/uuid.zig").text(self.journal.disk.generation), .sequence = try @import("barriers.zig").flush(self, deadline) }),
        .@"admin.snapshot" => try snapshot(self, a, deadline),
        .@"admin.checkpoint.pin" => |reference| try pin(self, reference.lease_id, a, deadline),
        .@"admin.checkpoint.release" => |reference| blk: {
            try @import("../storage/pins.zig").release(self.journal, reference.lease_id, deadline);
            break :blk try values.owned(a, .{ .lease_id = reference.lease_id, .released = true });
        },
        else => return null,
    };
    return .{ .request_id = request.envelope.request_id, .status = .ok, .result = result };
}

fn pause(self: *Engine, paused: bool, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    try @import("barriers.zig").pause(self, paused, deadline);
    return values.owned(a, .{ .admission = if (paused) "paused" else "resumed" });
}

fn snapshot(self: *Engine, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    const root = try @import("snapshots.zig").create(self, deadline);
    defer root.deinit();
    return values.owned(a, root.value);
}

fn pin(self: *Engine, id: []const u8, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    try self.barriers.lockUntil(deadline);
    defer self.barriers.unlock();
    _ = try @import("barriers.zig").flushLocked(self, deadline);
    const lease = try @import("../storage/pins.zig").pin(self.journal, id, deadline);
    defer lease.deinit();
    return values.owned(a, lease.value);
}

fn operation(self: *Engine, request_id: []const u8, id: []const u8, a: std.mem.Allocator, deadline: i128) !Response {
    const uuid = @import("../storage/uuid.zig");
    const parsed = try uuid.parse(id, true);
    const identity = try self.journal.lookup(parsed, deadline);
    const state: @import("../record.zig").ReceiptState = if (identity) |found| self.journal.status(found) else if (uuid.issued(parsed) + 604_800_000_000 < @import("../../platform/time.zig").micros()) .expired else .unknown;
    var result: Response = .{ .request_id = request_id, .status = .ok, .result = try values.owned(a, .{ .operation_id = id, .state = state }) };
    if (identity) |found| {
        const receipts = try a.alloc(@import("../protocol/response.zig").Receipt, 1);
        receipts[0] = try found.wire(a, state);
        result.receipts = receipts;
    }
    return result;
}
