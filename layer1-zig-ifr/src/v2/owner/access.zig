//! No-touch lookup under the canonical registry lock.
const Engine = @import("engine.zig").Engine;

pub fn peek(self: *Engine, pool_id: []const u8, id: u64, now: u64, deadline: i128) !@import("../store/node.zig").View {
    try @import("../validation.zig").poolId(pool_id);
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    self.registry.gets +|= 1;
    const pool = self.registry.pools.get(pool_id) orelse return error.PoolNotFound;
    const node = pool.records.get(id) orelse return error.MemoryNotFound;
    if (@import("../telemetry/attention.zig").expired(node.record.memory.retention, now)) return error.MemoryNotFound;
    self.registry.matches +|= 1;
    return node.view();
}
