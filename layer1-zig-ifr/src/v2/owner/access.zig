//! No-touch lookup under the canonical registry lock.
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Node = @import("../store/node.zig");
const model = @import("../record.zig");
const attention = @import("../telemetry/attention.zig");
const zone = @import("../store/zone.zig");

pub const Peeked = union(enum) {
    hot: Node.View,
    warm: model.Canonical,

    pub fn deinit(self: Peeked) void {
        switch (self) {
            .hot => |view| view.deinit(),
            .warm => {},
        }
    }
};

pub fn peek(self: *Engine, pool_id: []const u8, id: u64, now: u64, deadline: i128) !Node.View {
    try @import("../validation.zig").poolId(pool_id);
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    self.registry.gets +|= 1;
    const pool = self.registry.pools.get(pool_id) orelse return error.PoolNotFound;
    const node = pool.records.get(id) orelse return error.MemoryNotFound;
    if (attention.expired(node.record.memory.retention, now)) return error.MemoryNotFound;
    self.registry.matches +|= 1;
    return node.view();
}

pub fn peekAny(self: *Engine, pool_id: []const u8, id: u64, now: u64, deadline: i128, a: std.mem.Allocator) !Peeked {
    try @import("../validation.zig").poolId(pool_id);
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    self.registry.gets +|= 1;
    const pool = self.registry.pools.get(pool_id) orelse return error.PoolNotFound;
    if (pool.records.get(id)) |node| {
        if (attention.expired(node.record.memory.retention, now)) return error.MemoryNotFound;
        self.registry.matches +|= 1;
        return .{ .hot = node.view() };
    }
    const meta = pool.zone.warm.get(id) orelse return error.MemoryNotFound;
    if (zone.warmExpired(meta, now)) return error.MemoryNotFound;
    const dir = self.registry.data_dir orelse return error.CorruptStorage;
    const rec = try zone.disk.loadWarmRecord(a, dir, pool.id, id, meta.payload_sha256);
    if (attention.expired(rec.memory.retention, now)) return error.MemoryNotFound;
    self.registry.matches +|= 1;
    return .{ .warm = rec };
}
