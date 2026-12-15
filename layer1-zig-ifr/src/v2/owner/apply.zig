const std = @import("std");
const e = @import("effect.zig");
const cp = @import("apply_checkpoint.zig");
const zcp = @import("zone_checkpoint.zig");
const tz = @import("../store/transaction_zone.zig");
const zone = @import("../store/zone.zig");
const model = @import("../record.zig");

pub fn prepare(tx: *@import("../store/transaction.zig").Transaction, effect: e.Effect, a: std.mem.Allocator) !void {
    switch (effect) {
        .pool_put => |pool| try tx.preparePoolIncarnation(pool.pool_id, .{ .vector_space = pool.descriptor.vector_space, .capacity = pool.descriptor.capacity }, pool.incarnation),
        .pool_delete => |pool| try tx.preparePoolDeleteIncarnation(pool.pool_id, pool.incarnation),
        .pool_incarnation => |inc| try tx.prepareIncarnationRestore(inc.pool_id, inc.incarnation),
        .memory_delete => |memory| try tx.prepareDelete(memory.pool_id, try @import("../record.zig").positive(memory.memory_id)),
        .memory_put => |memory| {
            const body = try @import("../protocol/output.zig").encode(a, memory.record, @import("../protocol/json.zig").max_bytes);
            defer a.free(body);
            try tx.preparePut(memory.pool_id, body);
        },
        .memory_expire => |expiry| try @import("../store/lifecycle.zig").expiry(tx, expiry.candidate, expiry.cutoff_us),
        .experience_put => |exp| try prepareExperience(tx, exp, a),
        .session_state => |s| try tx.prepareSessionRestore(s.pool_id, s.session, s.head_seq, s.recent),
        .outbox_entry => |o| try tx.prepareOutboxEntry(o.entry),
        .outbox_ack => |ack| try tx.prepareOutboxAck(ack.up_to_seq),
        .outbox_meta => |m| try tx.prepareOutboxMeta(m.acked_seq, m.next_seq),
        .zone_demote => |z| try prepareZoneDemote(tx, z, a),
        .zone_promote => |z| try prepareZonePromote(tx, z, a),
        .zone_warm => |w| try tx.prepareZoneWarmRestore(w.pool_id, w.record, w.demoted_at_us),
        .zone_cold => |c| try tx.prepareZoneColdRestore(c.pool_id, try model.positive(c.memory_id), c.tags, c.occurred_at_us, try zone.parseHex32(c.payload_sha256), c.cold_peers, c.demoted_at_us),
    }
}

fn prepareZoneDemote(tx: *@import("../store/transaction.zig").Transaction, z: e.ZoneDemote, a: std.mem.Allocator) !void {
    const specs = try a.alloc(tz.DemoteSpec, z.entries.len);
    defer a.free(specs);
    for (z.entries, 0..) |entry, idx| {
        specs[idx] = .{
            .id = try model.positive(entry.memory_id),
            .payload_sha256 = try zone.parseHex32(entry.payload_sha256),
            .stored_bytes = entry.stored_bytes,
            .cold_peers = entry.cold_peers,
        };
    }
    try tx.prepareZoneDemote(z.pool_id, z.target_zone, z.demoted_at_us, specs);
}

fn prepareZonePromote(tx: *@import("../store/transaction.zig").Transaction, z: e.ZonePromote, a: std.mem.Allocator) !void {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const aa = arena.allocator();
    const pool = tx.registry.pools.get(z.pool_id) orelse return error.PoolNotFound;
    var bodies: std.ArrayList([]const u8) = .empty;
    for (z.warm_ids) |mem_id| {
        const id = try model.positive(mem_id);
        const meta = pool.zone.warm.get(id) orelse continue;
        const dir = tx.registry.data_dir orelse return error.CorruptStorage;
        const rec = try zone.disk.loadWarmRecord(aa, dir, pool.id, id, meta.payload_sha256);
        try bodies.append(aa, try @import("../protocol/output.zig").encode(aa, rec, @import("../protocol/json.zig").max_bytes));
    }
    for (z.restored_records) |rec| {
        try bodies.append(aa, try @import("../protocol/output.zig").encode(aa, rec, @import("../protocol/json.zig").max_bytes));
    }
    try tx.prepareZonePromote(z.pool_id, bodies.items);
}

fn prepareExperience(tx: *@import("../store/transaction.zig").Transaction, exp: e.ExperiencePut, a: std.mem.Allocator) !void {
    if (exp.records.len == 0 or exp.records.len > 4) return error.CorruptStorage;
    var bodies: [4][]const u8 = undefined;
    var mem_ids: [4][]const u8 = undefined;
    var encoded: usize = 0;
    defer for (bodies[0..encoded]) |buf| a.free(buf);
    for (exp.records, 0..) |rec, idx| {
        bodies[idx] = try @import("../protocol/output.zig").encode(a, rec, @import("../protocol/json.zig").max_bytes);
        mem_ids[idx] = rec.memory.memory_id;
        encoded = idx + 1;
    }
    const ids = mem_ids[0..exp.records.len];
    const occ_item: @import("../store/occurrence.zig").Occurrence = .{
        .session_seq = exp.session_head,
        .outbox_seq = exp.outbox_seq,
        .experience_id = exp.experience_id,
        .operation_id = exp.operation_id,
        .occurred_at_us = exp.occurred_at_us,
        .memory_ids = ids,
        .previous = exp.previous,
    };
    const outbox_item: @import("../store/outbox.zig").Entry = .{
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
        .memory_ids = ids,
        .previous = exp.previous,
    };
    try tx.prepareExperience(exp.pool_id, bodies[0..exp.records.len], exp.session, occ_item, outbox_item);
}

pub fn checkpoint(tx: *@import("../storage/lmdb.zig").Transaction, effect: e.Effect, a: std.mem.Allocator) !usize {
    var buffer: [256]u8 = undefined;
    switch (effect) {
        .pool_put => |pool| return cp.applyPoolPut(tx, pool, a),
        .memory_put => |memory| {
            const k = try e.key(&buffer, effect);
            const bytes = try e.row(a, effect);
            defer a.free(bytes);
            try tx.put(tx.env.canonical, k, bytes, false);
            try zcp.deleteZoneRows(tx, memory.pool_id, try model.positive(memory.record.memory.memory_id));
            return k.len + bytes.len;
        },
        .pool_incarnation, .session_state, .outbox_entry, .outbox_meta, .zone_warm, .zone_cold => {
            const k = try e.key(&buffer, effect);
            const bytes = try e.row(a, effect);
            defer a.free(bytes);
            try tx.put(tx.env.canonical, k, bytes, false);
            return k.len + bytes.len;
        },
        .memory_delete => |memory| {
            const id = try model.positive(memory.memory_id);
            try tx.delete(tx.env.canonical, try e.memoryKey(&buffer, memory.pool_id, id));
            try zcp.deleteZoneRows(tx, memory.pool_id, id);
        },
        .pool_delete => |pool| return cp.applyPoolDelete(tx, pool, a),
        .memory_expire => |expiry| return @import("checkpoint_lifecycle.zig").apply(tx, expiry, a),
        .experience_put => |exp| return cp.applyExperience(tx, exp, a),
        .outbox_ack => |ack| return cp.applyOutboxAck(tx, ack, a),
        .zone_demote => |z| return zcp.applyZoneDemote(tx, z, a),
        .zone_promote => |z| return zcp.applyZonePromote(tx, z, a),
    }
    return 128; // Deletes are bounded separately in 128-row prefix transactions.
}
