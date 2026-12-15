const record = @import("../record.zig");
const identities = @import("../storage/identity.zig");
pub const Key = struct {
    pool: [64]u8 = @splat(0),
    len: u8,
    id: u64,
    origin: identities.Identity,
    pub fn name(self: *const Key) []const u8 {
        return self.pool[0..self.len];
    }
};
pub const Seed = struct { key: Key };

pub fn seed(pool: []const u8, source: record.Canonical) !Seed {
    try @import("../validation.zig").poolId(pool);
    var key: Key = .{ .len = @intCast(pool.len), .id = try record.positive(source.memory.memory_id), .origin = try identities.Identity.from(source.provenance.receipt) };
    @memcpy(key.pool[0..pool.len], pool);
    return .{ .key = key };
}

pub fn same(source: record.Canonical, expected: record.Provenance) bool {
    if (source.provenance.layer != expected.layer) return false;
    const left = identities.Identity.from(source.provenance.receipt) catch return false;
    const right = identities.Identity.from(expected.receipt) catch return false;
    return identities.equal(left, right);
}
