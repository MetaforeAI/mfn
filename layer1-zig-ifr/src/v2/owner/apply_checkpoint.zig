//! Checkpoint-build folding for pool incarnations, experiences, sessions, and outbox rows.
const std = @import("std");
const e = @import("effect.zig");
const lmdb = @import("../storage/lmdb.zig");
const occ = @import("../store/occurrence.zig");

pub fn applyPoolPut(tx: *lmdb.Transaction, pool: e.PoolPut, a: std.mem.Allocator) !usize {
    var buffer: [256]u8 = undefined;
    const pool_key = try e.key(&buffer, .{ .pool_put = pool });
    const bytes = try e.row(a, .{ .pool_put = pool });
    defer a.free(bytes);
    try tx.put(tx.env.canonical, pool_key, bytes, false);
    var tomb_buf: [128]u8 = undefined;
    const tomb_key = try std.fmt.bufPrint(&tomb_buf, "\x02{s}", .{pool.pool_id});
    try tx.delete(tx.env.canonical, tomb_key);
    return pool_key.len + bytes.len;
}

pub fn applyPoolDelete(tx: *lmdb.Transaction, pool: e.PoolDelete, a: std.mem.Allocator) !usize {
    var buffer: [128]u8 = undefined;
    const inc = try resolveDeleteIncarnation(tx, pool, a);
    const live_key = try std.fmt.bufPrint(&buffer, "\x00{s}", .{pool.pool_id});
    try tx.delete(tx.env.canonical, live_key);
    try deletePrefixRows(tx, 1, pool.pool_id);
    try deletePrefixRows(tx, 3, pool.pool_id);
    try deletePrefixRows(tx, 6, pool.pool_id);
    try deletePrefixRows(tx, 7, pool.pool_id);
    const tomb_key = try std.fmt.bufPrint(&buffer, "\x02{s}", .{pool.pool_id});
    const tomb: e.Effect = .{ .pool_incarnation = .{ .pool_id = pool.pool_id, .incarnation = inc } };
    const bytes = try e.row(a, tomb);
    defer a.free(bytes);
    try tx.put(tx.env.canonical, tomb_key, bytes, false);
    return tomb_key.len + bytes.len + 128;
}

fn resolveDeleteIncarnation(tx: *lmdb.Transaction, pool: e.PoolDelete, a: std.mem.Allocator) !u64 {
    if (pool.incarnation > 0) return pool.incarnation;
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    var buf: [128]u8 = undefined;
    const live_key = try std.fmt.bufPrint(&buf, "\x00{s}", .{pool.pool_id});
    if (try tx.get(tx.env.canonical, live_key)) |raw| {
        const prev = try e.decodeRow(arena.allocator(), raw);
        if (prev != .pool_put) return error.CorruptStorage;
        return prev.pool_put.incarnation + 1;
    }
    const tomb_key = try std.fmt.bufPrint(&buf, "\x02{s}", .{pool.pool_id});
    if (try tx.get(tx.env.canonical, tomb_key)) |raw| {
        const prev = try e.decodeRow(arena.allocator(), raw);
        if (prev != .pool_incarnation) return error.CorruptStorage;
        return prev.pool_incarnation.incarnation + 1;
    }
    return 1;
}

fn deletePrefixRows(tx: *lmdb.Transaction, tag: u8, pool_id: []const u8) !void {
    var buffer: [72]u8 = undefined;
    const prefix = try std.fmt.bufPrint(&buffer, "{c}{s}\x00", .{ tag, pool_id });
    while (try lmdb.deletePrefix(tx, prefix)) {
        const env = tx.env;
        try tx.commit();
        tx.* = try lmdb.Transaction.begin(env, false);
    }
}

pub fn applyExperience(tx: *lmdb.Transaction, exp: e.ExperiencePut, a: std.mem.Allocator) !usize {
    var written: usize = 0;
    var mem_ids: [4][]const u8 = undefined;
    for (exp.records, 0..) |rec, idx| {
        mem_ids[idx] = rec.memory.memory_id;
        written += try putMemoryRow(tx, exp.pool_id, rec, a);
    }
    const ids = mem_ids[0..exp.records.len];
    written += try putSessionRow(tx, exp, ids, a);
    written += try putOutboxRow(tx, exp, ids, a);
    return written;
}

fn putMemoryRow(tx: *lmdb.Transaction, pool_id: []const u8, rec: @import("../record.zig").Canonical, a: std.mem.Allocator) !usize {
    var buffer: [128]u8 = undefined;
    const item: e.Effect = .{ .memory_put = .{ .pool_id = pool_id, .record = rec } };
    const k = try e.key(&buffer, item);
    const bytes = try e.row(a, item);
    defer a.free(bytes);
    try tx.put(tx.env.canonical, k, bytes, false);
    try @import("zone_checkpoint.zig").deleteZoneRows(tx, pool_id, try @import("../record.zig").positive(rec.memory.memory_id));
    return k.len + bytes.len;
}

fn putSessionRow(tx: *lmdb.Transaction, exp: e.ExperiencePut, mem_ids: []const []const u8, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    var buffer: [256]u8 = undefined;
    const k = try e.sessionKey(&buffer, exp.pool_id, exp.session);
    var list: std.ArrayList(occ.Occurrence) = .empty;
    var head_seq = exp.session_head;
    if (try tx.get(tx.env.canonical, k)) |existing_raw| {
        const prev = try e.decodeRow(aa, existing_raw);
        if (prev != .session_state) return error.CorruptStorage;
        if (prev.session_state.head_seq > head_seq) head_seq = prev.session_state.head_seq;
        try list.appendSlice(aa, prev.session_state.recent);
    }
    try list.append(aa, .{
        .session_seq = exp.session_head,
        .outbox_seq = exp.outbox_seq,
        .experience_id = exp.experience_id,
        .operation_id = exp.operation_id,
        .occurred_at_us = exp.occurred_at_us,
        .memory_ids = mem_ids,
        .previous = exp.previous,
    });
    const start = list.items.len -| occ.max_per_session;
    const updated: e.Effect = .{ .session_state = .{
        .pool_id = exp.pool_id,
        .pool_incarnation = exp.pool_incarnation,
        .session = exp.session,
        .head_seq = head_seq,
        .recent = list.items[start..],
    } };
    const bytes = try e.row(aa, updated);
    try tx.put(tx.env.canonical, k, bytes, false);
    return k.len + bytes.len;
}

fn putOutboxRow(tx: *lmdb.Transaction, exp: e.ExperiencePut, mem_ids: []const []const u8, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    const meta = try readOutboxMeta(tx, aa);
    var written: usize = 0;
    if (exp.outbox_seq > meta.acked_seq) {
        var kbuf: [16]u8 = undefined;
        const k = try e.outboxKey(&kbuf, exp.outbox_seq);
        const item: e.Effect = .{ .outbox_entry = .{ .entry = .{
            .outbox_seq = exp.outbox_seq,
            .pool_id = exp.pool_id,
            .pool_incarnation = exp.pool_incarnation,
            .experience_id = exp.experience_id,
            .operation_id = exp.operation_id,
            .intent_hash = exp.intent_hash,
            .origin_node_id = exp.origin_node_id,
            .origin_seq = exp.origin_seq,
            .session = exp.session,
            .session_head = exp.session_head,
            .occurred_at_us = exp.occurred_at_us,
            .memory_ids = mem_ids,
            .previous = exp.previous,
        } } };
        const bytes = try e.row(aa, item);
        try tx.put(tx.env.canonical, k, bytes, false);
        written += k.len + bytes.len;
    }
    const next_seq = @max(meta.next_seq, exp.outbox_seq + 1);
    written += try writeOutboxMeta(tx, meta.acked_seq, next_seq, aa);
    return written;
}

pub fn applyOutboxAck(tx: *lmdb.Transaction, ack: e.OutboxAck, a: std.mem.Allocator) !usize {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    const meta = try readOutboxMeta(tx, aa);
    const acked = @max(meta.acked_seq, ack.up_to_seq);
    const next_seq = @max(meta.next_seq, acked + 1);
    const written = try writeOutboxMeta(tx, acked, next_seq, aa);
    var end_buf: [16]u8 = undefined;
    const end_key = try e.outboxKey(&end_buf, acked);
    while (try lmdb.deleteRange(tx, "\x04", end_key)) {
        const env = tx.env;
        try tx.commit();
        tx.* = try lmdb.Transaction.begin(env, false);
    }
    return written + 128;
}

fn readOutboxMeta(tx: *lmdb.Transaction, a: std.mem.Allocator) !e.OutboxMeta {
    const raw = (try tx.get(tx.env.canonical, "\x05ack")) orelse return .{ .acked_seq = 0, .next_seq = 1 };
    const decoded = try e.decodeRow(a, raw);
    if (decoded != .outbox_meta) return error.CorruptStorage;
    return decoded.outbox_meta;
}

fn writeOutboxMeta(tx: *lmdb.Transaction, acked_seq: u64, next_seq: u64, a: std.mem.Allocator) !usize {
    const item: e.Effect = .{ .outbox_meta = .{ .acked_seq = acked_seq, .next_seq = next_seq } };
    const bytes = try e.row(a, item);
    try tx.put(tx.env.canonical, "\x05ack", bytes, false);
    return 4 + bytes.len;
}
