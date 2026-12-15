//! Checkpoint-build LMDB folding for Warm records and Cold stubs.
const std = @import("std");
const e = @import("effect.zig");
const lmdb = @import("../storage/lmdb.zig");
const model = @import("../record.zig");

pub fn applyZoneDemote(tx: *lmdb.Transaction, z: e.ZoneDemote, a: std.mem.Allocator) !usize {
    return switch (z.target_zone) {
        .warm => foldDemoteWarm(tx, z, a),
        .cold => foldDemoteCold(tx, z, a),
    };
}

fn foldDemoteWarm(tx: *lmdb.Transaction, z: e.ZoneDemote, a: std.mem.Allocator) !usize {
    var written: usize = 0;
    for (z.entries) |entry| {
        written += try moveHotToWarm(tx, z.pool_id, entry.memory_id, z.demoted_at_us, a);
    }
    return @max(written, 64);
}

fn moveHotToWarm(tx: *lmdb.Transaction, pool_id: []const u8, mem_id: []const u8, demoted_at_us: u64, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    const id = try model.positive(mem_id);
    var hot_buf: [128]u8 = undefined;
    const hot_key = try e.memoryKey(&hot_buf, pool_id, id);
    const raw = (try tx.get(tx.env.canonical, hot_key)) orelse return 0;
    const decoded = try e.decodeRow(aa, raw);
    if (decoded != .memory_put) return error.CorruptStorage;
    if (decoded.memory_put.record.memory.retention.pinned) return 0;
    const warm_item: e.Effect = .{ .zone_warm = .{ .pool_id = pool_id, .demoted_at_us = demoted_at_us, .record = decoded.memory_put.record } };
    var warm_buf: [128]u8 = undefined;
    const warm_key = try e.zoneKey(&warm_buf, 6, pool_id, id);
    const bytes = try e.row(aa, warm_item);
    try tx.put(tx.env.canonical, warm_key, bytes, false);
    try tx.delete(tx.env.canonical, hot_key);
    return warm_key.len + bytes.len;
}

fn foldDemoteCold(tx: *lmdb.Transaction, z: e.ZoneDemote, a: std.mem.Allocator) !usize {
    var written: usize = 0;
    for (z.entries) |entry| {
        written += try moveLocalToCold(tx, z.pool_id, entry, z.demoted_at_us, a);
    }
    return @max(written, 64);
}

fn moveLocalToCold(tx: *lmdb.Transaction, pool_id: []const u8, entry: e.ZoneDemoteEntry, demoted_at_us: u64, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    const id = try model.positive(entry.memory_id);
    const rec = (try findLocalRecord(tx, pool_id, id, aa)) orelse return 0;
    if (rec.memory.retention.pinned) return 0;
    var hot_buf: [128]u8 = undefined;
    var warm_buf: [128]u8 = undefined;
    var cold_buf: [128]u8 = undefined;
    try tx.delete(tx.env.canonical, try e.memoryKey(&hot_buf, pool_id, id));
    try tx.delete(tx.env.canonical, try e.zoneKey(&warm_buf, 6, pool_id, id));
    const cold_item: e.Effect = .{ .zone_cold = .{
        .pool_id = pool_id,
        .memory_id = entry.memory_id,
        .tags = rec.memory.tags,
        .occurred_at_us = rec.occurred_at_us,
        .payload_sha256 = entry.payload_sha256,
        .cold_peers = entry.cold_peers,
        .demoted_at_us = demoted_at_us,
    } };
    const cold_key = try e.zoneKey(&cold_buf, 7, pool_id, id);
    const bytes = try e.row(aa, cold_item);
    try tx.put(tx.env.canonical, cold_key, bytes, false);
    return cold_key.len + bytes.len;
}

fn findLocalRecord(tx: *lmdb.Transaction, pool_id: []const u8, id: u64, a: std.mem.Allocator) !?model.Canonical {
    var buf: [128]u8 = undefined;
    if (try tx.get(tx.env.canonical, try e.zoneKey(&buf, 6, pool_id, id))) |raw| {
        const decoded = try e.decodeRow(a, raw);
        if (decoded != .zone_warm) return error.CorruptStorage;
        return decoded.zone_warm.record;
    }
    if (try tx.get(tx.env.canonical, try e.memoryKey(&buf, pool_id, id))) |raw| {
        const decoded = try e.decodeRow(a, raw);
        if (decoded != .memory_put) return error.CorruptStorage;
        return decoded.memory_put.record;
    }
    return null;
}

pub fn applyZonePromote(tx: *lmdb.Transaction, z: e.ZonePromote, a: std.mem.Allocator) !usize {
    var written: usize = 0;
    for (z.warm_ids) |mem_id| {
        written += try moveWarmToHot(tx, z.pool_id, mem_id, a);
    }
    for (z.restored_records) |rec| {
        written += try restoreColdToHot(tx, z.pool_id, rec, a);
    }
    return @max(written, 64);
}

fn moveWarmToHot(tx: *lmdb.Transaction, pool_id: []const u8, mem_id: []const u8, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    const id = try model.positive(mem_id);
    var warm_buf: [128]u8 = undefined;
    const warm_key = try e.zoneKey(&warm_buf, 6, pool_id, id);
    const raw = (try tx.get(tx.env.canonical, warm_key)) orelse return 0;
    const decoded = try e.decodeRow(aa, raw);
    if (decoded != .zone_warm) return error.CorruptStorage;
    const hot_item: e.Effect = .{ .memory_put = .{ .pool_id = pool_id, .record = decoded.zone_warm.record } };
    var hot_buf: [128]u8 = undefined;
    var cold_buf: [128]u8 = undefined;
    const hot_key = try e.memoryKey(&hot_buf, pool_id, id);
    const bytes = try e.row(aa, hot_item);
    try tx.put(tx.env.canonical, hot_key, bytes, false);
    try tx.delete(tx.env.canonical, warm_key);
    try tx.delete(tx.env.canonical, try e.zoneKey(&cold_buf, 7, pool_id, id));
    return hot_key.len + bytes.len;
}

fn restoreColdToHot(tx: *lmdb.Transaction, pool_id: []const u8, rec: model.Canonical, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    const id = try model.positive(rec.memory.memory_id);
    const hot_item: e.Effect = .{ .memory_put = .{ .pool_id = pool_id, .record = rec } };
    var hot_buf: [128]u8 = undefined;
    var warm_buf: [128]u8 = undefined;
    var cold_buf: [128]u8 = undefined;
    const hot_key = try e.memoryKey(&hot_buf, pool_id, id);
    const bytes = try e.row(aa, hot_item);
    try tx.put(tx.env.canonical, hot_key, bytes, false);
    try tx.delete(tx.env.canonical, try e.zoneKey(&warm_buf, 6, pool_id, id));
    try tx.delete(tx.env.canonical, try e.zoneKey(&cold_buf, 7, pool_id, id));
    return hot_key.len + bytes.len;
}

pub fn deleteZoneRows(tx: *lmdb.Transaction, pool_id: []const u8, id: u64) !void {
    var warm_buf: [128]u8 = undefined;
    var cold_buf: [128]u8 = undefined;
    try tx.delete(tx.env.canonical, try e.zoneKey(&warm_buf, 6, pool_id, id));
    try tx.delete(tx.env.canonical, try e.zoneKey(&cold_buf, 7, pool_id, id));
}
