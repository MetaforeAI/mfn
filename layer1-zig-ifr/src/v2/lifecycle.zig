const record = @import("record.zig");
pub const ExpiryCandidate = struct {
    pool_id: []const u8,
    memory_id: []const u8,
    content_revision: []const u8,
    provenance: record.Provenance,
    expires_at_us: u64,

    pub fn validate(self: ExpiryCandidate) !void {
        try self.provenance.validate(self.content_revision);
        _ = try record.positive(self.memory_id);
        @import("validation.zig").poolId(self.pool_id) catch return record.Invalid;
    }
};
