const std = @import("std");
const ids = @import("../storage/identity.zig");
const uuid = @import("../storage/uuid.zig");
const e = @import("effect.zig");

pub fn validate(effect: e.Effect, generation: uuid.Uuid, boundary: u64, event: ?ids.Identity) !void {
    switch (effect) {
        .memory_put => |memory| try record(memory.record, generation, boundary, event),
        .experience_put => |exp| try experience(exp, generation, boundary, event),
        .memory_expire => |expiry| {
            try expiry.candidate.validate();
            const origin = try provenance(expiry.candidate.provenance, generation, boundary);
            if (expiry.cutoff_us < expiry.candidate.expires_at_us or origin.sequence >= boundary) return error.CorruptStorage;
        },
        .pool_incarnation => |inc| if (inc.incarnation == 0) return error.CorruptStorage,
        .session_state => |s| {
            if (s.pool_incarnation == 0 or s.head_seq == 0) return error.CorruptStorage;
            s.session.validate() catch return error.CorruptStorage;
        },
        .outbox_entry => |o| {
            if (o.entry.outbox_seq == 0 or o.entry.pool_incarnation == 0 or o.entry.session_head == 0) return error.CorruptStorage;
            o.entry.session.validate() catch return error.CorruptStorage;
            if (!@import("../protocol/payload.zig").validIntentHash(o.entry.intent_hash)) return error.CorruptStorage;
        },
        .outbox_meta => |m| if (m.next_seq == 0) return error.CorruptStorage,
        else => {},
    }
}

fn experience(exp: e.ExperiencePut, generation: uuid.Uuid, boundary: u64, event: ?ids.Identity) !void {
    if (exp.records.len == 0 or exp.records.len > 4) return error.CorruptStorage;
    if (exp.pool_incarnation == 0 or exp.session_head == 0 or exp.outbox_seq == 0) return error.CorruptStorage;
    if (!@import("../protocol/payload.zig").validIntentHash(exp.intent_hash)) return error.CorruptStorage;
    for (exp.records) |item| try record(item, generation, boundary, event);
}

fn provenance(value: @import("../record.zig").Provenance, generation: uuid.Uuid, boundary: u64) !ids.Identity {
    const identity = try ids.Identity.from(value.receipt);
    if (value.layer != 1 or !std.mem.eql(u8, &identity.generation, &generation) or identity.sequence > boundary) return error.CorruptStorage;
    return identity;
}

fn record(value: @import("../record.zig").Canonical, generation: uuid.Uuid, boundary: u64, event: ?ids.Identity) !void {
    try value.validate();
    const origin = try provenance(value.provenance, generation, boundary);
    const telemetry = try ids.Identity.from(value.telemetry_receipt);
    if (telemetry.sequence > boundary) return error.CorruptStorage;
    if (event) |identity| if (!ids.equal(origin, identity) or !ids.equal(telemetry, identity)) return error.CorruptStorage;
}
