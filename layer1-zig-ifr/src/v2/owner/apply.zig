const std = @import("std");
const e = @import("effect.zig");
const cp = @import("apply_checkpoint.zig");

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
    }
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
        .memory_put, .pool_incarnation, .session_state, .outbox_entry, .outbox_meta => {
            const k = try e.key(&buffer, effect);
            const bytes = try e.row(a, effect);
            defer a.free(bytes);
            try tx.put(tx.env.canonical, k, bytes, false);
            return k.len + bytes.len;
        },
        .memory_delete => |memory| try tx.delete(tx.env.canonical, try e.memoryKey(&buffer, memory.pool_id, try @import("../record.zig").positive(memory.memory_id))),
        .pool_delete => |pool| return cp.applyPoolDelete(tx, pool, a),
        .memory_expire => |expiry| return @import("checkpoint_lifecycle.zig").apply(tx, expiry, a),
        .experience_put => |exp| return cp.applyExperience(tx, exp, a),
        .outbox_ack => |ack| return cp.applyOutboxAck(tx, ack, a),
    }
    return 128; // Deletes are bounded separately in 128-row prefix transactions.
}
