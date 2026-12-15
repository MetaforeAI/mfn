//! The immutable expiry guard carried from admission to durable completion.
const std = @import("std");
const model = @import("../record.zig");
pub const Candidate = @import("../lifecycle.zig").ExpiryCandidate;
pub const Value = struct {
    key: @import("../telemetry/model.zig").Key,
    expires_at_us: u64,
    pub const wire = toWire;
};

pub fn from(candidate: Candidate) !Value {
    try candidate.validate();
    if (candidate.provenance.layer != 1) return error.InvalidRecord;
    var key: @import("../telemetry/model.zig").Key = .{ .len = @intCast(candidate.pool_id.len), .id = try model.positive(candidate.memory_id), .origin = try @import("../storage/identity.zig").Identity.from(candidate.provenance.receipt) };
    @memcpy(key.pool[0..key.len], candidate.pool_id);
    return .{ .key = key, .expires_at_us = candidate.expires_at_us };
}

fn toWire(value: Value, a: std.mem.Allocator) !Candidate {
    return .{ .pool_id = try a.dupe(u8, value.key.name()), .memory_id = try std.fmt.allocPrint(a, "{d}", .{value.key.id}), .content_revision = try std.fmt.allocPrint(a, "{d}", .{value.key.origin.sequence}), .provenance = .{ .layer = 1, .receipt = try value.key.origin.origin(a) }, .expires_at_us = value.expires_at_us };
}
