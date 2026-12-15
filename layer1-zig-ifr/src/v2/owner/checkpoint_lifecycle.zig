const std = @import("std");
const db = @import("../storage/lmdb.zig");
const e = @import("effect.zig");

pub fn apply(tx: *db.Transaction, expiry: e.MemoryExpire, a: std.mem.Allocator) !usize {
    const pool = expiry.candidate.pool_id;
    const id = expiry.candidate.memory_id;
    var buffer: [128]u8 = undefined;
    const key = try e.memoryKey(&buffer, pool, try @import("../record.zig").positive(id));
    const old = try tx.get(tx.env.canonical, key) orelse return 0;
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const stored = try e.decodeRow(arena.allocator(), old);
    if (stored != .memory_put) return error.CorruptStorage;
    if (expiry.cutoff_us < expiry.candidate.expires_at_us) return error.CorruptStorage;
    if (@import("../store/lifecycle.zig").matches(stored.memory_put.record, expiry.candidate)) try tx.delete(tx.env.canonical, key);
    return key.len;
}
