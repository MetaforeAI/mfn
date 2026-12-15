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
            const p = @import("../protocol/payload.zig");
            if (o.entry.outbox_seq == 0 or o.entry.pool_incarnation == 0 or o.entry.session_head == 0) return error.CorruptStorage;
            o.entry.session.validate() catch return error.CorruptStorage;
            if (!p.validIntentHash(o.entry.intent_hash) or !p.validOrigin(o.entry.origin_node_id, o.entry.origin_seq)) return error.CorruptStorage;
        },
        .outbox_meta => |m| if (m.next_seq == 0) return error.CorruptStorage,
        .zone_demote => |z| try zoneDemote(z),
        .zone_promote => |z| try zonePromote(z, generation, boundary),
        .zone_warm => |w| try record(w.record, generation, boundary, null),
        .zone_cold => |c| try zoneCold(c),
        else => {},
    }
}

fn zoneDemote(z: e.ZoneDemote) !void {
    const pz = @import("../protocol/zone.zig");
    if (z.entries.len > pz.max_demote_ids) return error.CorruptStorage;
    for (z.entries) |entry| {
        _ = @import("../record.zig").positive(entry.memory_id) catch return error.CorruptStorage;
        if (!pz.isLowerHex64(entry.payload_sha256) or entry.stored_bytes == 0) return error.CorruptStorage;
        if (z.target_zone == .cold) try validateColdPeers(entry.cold_peers);
    }
}

fn validateColdPeers(peers: []const []const u8) !void {
    const pz = @import("../protocol/zone.zig");
    const p = @import("../protocol/payload.zig");
    if (peers.len == 0 or peers.len > pz.max_cold_replicas) return error.CorruptStorage;
    for (peers) |peer| if (!p.validOriginNodeId(peer)) return error.CorruptStorage;
}

fn zonePromote(z: e.ZonePromote, generation: uuid.Uuid, boundary: u64) !void {
    const pz = @import("../protocol/zone.zig");
    if (z.warm_ids.len + z.restored_records.len > pz.max_promote_ids) return error.CorruptStorage;
    for (z.warm_ids) |id| _ = @import("../record.zig").positive(id) catch return error.CorruptStorage;
    for (z.restored_records) |item| try record(item, generation, boundary, null);
}

fn zoneCold(c: e.ZoneCold) !void {
    const pz = @import("../protocol/zone.zig");
    _ = @import("../record.zig").positive(c.memory_id) catch return error.CorruptStorage;
    @import("../validation.zig").tags(c.tags) catch return error.CorruptStorage;
    if (!pz.isLowerHex64(c.payload_sha256)) return error.CorruptStorage;
    try validateColdPeers(c.cold_peers);
}

fn experience(exp: e.ExperiencePut, generation: uuid.Uuid, boundary: u64, event: ?ids.Identity) !void {
    const p = @import("../protocol/payload.zig");
    if (exp.records.len == 0 or exp.records.len > 4) return error.CorruptStorage;
    if (exp.pool_incarnation == 0 or exp.session_head == 0 or exp.outbox_seq == 0) return error.CorruptStorage;
    if (!p.validIntentHash(exp.intent_hash) or !p.validOrigin(exp.origin_node_id, exp.origin_seq)) return error.CorruptStorage;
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
