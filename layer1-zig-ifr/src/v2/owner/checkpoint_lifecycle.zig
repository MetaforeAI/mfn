const std = @import("std");
const db = @import("../storage/lmdb.zig");
const e = @import("effect.zig");

pub fn apply(tx: *db.Transaction, expiry: e.MemoryExpire, a: std.mem.Allocator) !usize {
    const pool = expiry.candidate.pool_id;
    const id = try @import("../record.zig").positive(expiry.candidate.memory_id);
    if (expiry.cutoff_us < expiry.candidate.expires_at_us) return error.CorruptStorage;
    var buffer: [128]u8 = undefined;
    const hot_key = try e.memoryKey(&buffer, pool, id);
    if (try tx.get(tx.env.canonical, hot_key)) |old| {
        return try expireRow(tx, hot_key, old, expiry.candidate, false, a);
    }
    const warm_key = try e.zoneKey(&buffer, 6, pool, id);
    if (try tx.get(tx.env.canonical, warm_key)) |old| {
        return try expireRow(tx, warm_key, old, expiry.candidate, true, a);
    }
    return 0;
}

fn expireRow(tx: *db.Transaction, key: []const u8, old: []const u8, candidate: @import("../lifecycle.zig").ExpiryCandidate, warm: bool, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const stored = try e.decodeRow(arena.allocator(), old);
    const rec = if (warm) blk: {
        if (stored != .zone_warm) return error.CorruptStorage;
        break :blk stored.zone_warm.record;
    } else blk: {
        if (stored != .memory_put) return error.CorruptStorage;
        break :blk stored.memory_put.record;
    };
    if (@import("../store/lifecycle.zig").matches(rec, candidate)) try tx.delete(tx.env.canonical, key);
    return key.len;
}
