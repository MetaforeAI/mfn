const std = @import("std");
const model = @import("../record.zig");
const json = @import("../protocol/json.zig");
const payload = @import("../protocol/payload.zig");
const proto_zone = @import("../protocol/zone.zig");
const occ = @import("../store/occurrence.zig");
const ob = @import("../store/outbox.zig");

pub const PoolPut = struct { format_version: u8 = 1, kind: enum { pool_put } = .pool_put, pool_id: []const u8, descriptor: payload.Descriptor, incarnation: u64 = 1 };
pub const PoolDelete = struct { format_version: u8 = 1, kind: enum { pool_delete } = .pool_delete, pool_id: []const u8, incarnation: u64 = 0 };
pub const PoolIncarnation = struct { format_version: u8 = 1, kind: enum { pool_incarnation } = .pool_incarnation, pool_id: []const u8, incarnation: u64 };
/// In memory only; its stored form (format 2) is `stored.Put` plus an attachment.
pub const MemoryPut = struct { pool_id: []const u8, record: model.Canonical };
pub const MemoryDelete = struct { format_version: u8 = 1, kind: enum { memory_delete } = .memory_delete, pool_id: []const u8, memory_id: []const u8 };
pub const MemoryExpire = struct { format_version: u8 = 1, kind: enum { memory_expire } = .memory_expire, candidate: @import("../lifecycle.zig").ExpiryCandidate, cutoff_us: u64 };
/// In memory only; its stored form (format 2) is `stored_experience.Wire` plus an attachment.
pub const ExperiencePut = struct {
    pool_id: []const u8,
    pool_incarnation: u64,
    experience_id: []const u8,
    operation_id: []const u8,
    intent_hash: ?[]const u8 = null,
    origin_node_id: ?[]const u8 = null,
    origin_seq: ?u64 = null,
    session: payload.Session,
    occurred_at_us: u64,
    predecessor_memory_id: ?[]const u8 = null,
    session_head: u64,
    outbox_seq: u64,
    previous: []const []const u8,
    records: []const model.Canonical,
};
pub const SessionState = struct {
    format_version: u8 = 1,
    kind: enum { session_state } = .session_state,
    pool_id: []const u8,
    pool_incarnation: u64,
    session: payload.Session,
    head_seq: u64,
    recent: []const occ.Occurrence,
};
pub const OutboxEntry = struct { format_version: u8 = 1, kind: enum { outbox_entry } = .outbox_entry, entry: ob.Entry };
pub const OutboxAck = struct { format_version: u8 = 1, kind: enum { outbox_ack } = .outbox_ack, up_to_seq: u64 };
pub const OutboxMeta = struct { format_version: u8 = 1, kind: enum { outbox_meta } = .outbox_meta, acked_seq: u64, next_seq: u64 };
pub const ZoneDemoteEntry = struct {
    memory_id: []const u8,
    payload_sha256: []const u8,
    stored_bytes: u64,
    cold_peers: []const []const u8 = &.{},
};
pub const ZoneDemote = struct {
    format_version: u8 = 1,
    kind: enum { zone_demote } = .zone_demote,
    pool_id: []const u8,
    target_zone: proto_zone.TargetZone,
    demoted_at_us: u64,
    entries: []const ZoneDemoteEntry,
};
pub const ZonePromote = struct {
    format_version: u8 = 1,
    kind: enum { zone_promote } = .zone_promote,
    pool_id: []const u8,
    warm_ids: []const []const u8,
    restored_records: []const model.Canonical,
};
/// Checkpoint-only Warm row; stored as format 2 (`stored.WarmPut` + binary attachment).
pub const ZoneWarm = struct { pool_id: []const u8, demoted_at_us: u64, record: model.Canonical };
pub const ZoneCold = struct {
    format_version: u8 = 1,
    kind: enum { zone_cold } = .zone_cold,
    pool_id: []const u8,
    memory_id: []const u8,
    tags: []const []const u8,
    occurred_at_us: u64,
    payload_sha256: []const u8,
    cold_peers: []const []const u8,
    demoted_at_us: u64,
};
pub const Effect = union(enum) {
    pool_put: PoolPut,
    pool_delete: PoolDelete,
    pool_incarnation: PoolIncarnation,
    memory_put: MemoryPut,
    memory_delete: MemoryDelete,
    memory_expire: MemoryExpire,
    experience_put: ExperiencePut,
    session_state: SessionState,
    outbox_entry: OutboxEntry,
    outbox_ack: OutboxAck,
    outbox_meta: OutboxMeta,
    zone_demote: ZoneDemote,
    zone_promote: ZonePromote,
    zone_warm: ZoneWarm,
    zone_cold: ZoneCold,
};

/// The effect a stored body holds: its JSON `value` and its binary `attachment`.
/// Only `memory_put` and `experience_put` carry non-empty attachments.
pub fn decode(a: std.mem.Allocator, value: std.json.Value, attachment: []const u8) !Effect {
    if (value != .object) return error.CorruptStorage;
    if (!value.object.contains("format_version")) return error.UnsupportedStorage;
    const kind = value.object.get("kind") orelse return error.CorruptStorage;
    if (kind != .string) return error.CorruptStorage;
    const tag = std.meta.stringToEnum(std.meta.Tag(Effect), kind.string) orelse return error.UnsupportedStorage;
    if (tag != .memory_put and tag != .experience_put and tag != .zone_warm and attachment.len != 0) return error.CorruptStorage;
    const result: Effect = switch (tag) {
        .pool_put => .{ .pool_put = try decodePool(a, value) },
        .memory_put => .{ .memory_put = try @import("stored.zig").decode(a, value, attachment) },
        .experience_put => .{ .experience_put = try @import("stored_experience.zig").decode(a, value, attachment) },
        .zone_warm => .{ .zone_warm = try @import("stored.zig").decodeWarm(a, value, attachment) },
        inline else => |selected| @unionInit(Effect, @tagName(selected), try json.typed(@FieldType(Effect, @tagName(selected)), a, value)),
    };
    try checkVersion(result);
    if (poolName(result)) |pool| try @import("../validation.zig").poolId(pool);
    return result;
}

fn checkVersion(result: Effect) !void {
    switch (result) {
        .memory_put, .experience_put, .zone_warm => {}, // Format 2 checked by their decoders.
        inline else => |item| if (item.format_version != 1) return error.UnsupportedStorage,
    }
}

/// Read the stored mode as a name, not as Zig's string-or-ordinal enum encoding.
fn decodePool(a: std.mem.Allocator, value: std.json.Value) !PoolPut {
    const Space = struct { id: []const u8, dimensions: usize, mode: []const u8 };
    const Descriptor = struct { capacity: usize, vector_space: Space };
    const Wire = struct { format_version: u8, kind: enum { pool_put }, pool_id: []const u8, descriptor: Descriptor, incarnation: u64 = 1 };
    const wire = json.typed(Wire, a, value) catch |err| switch (err) {
        error.OutOfMemory => return error.OutOfMemory,
        else => return error.CorruptStorage,
    };
    if (wire.incarnation == 0) return error.CorruptStorage;
    const raw = wire.descriptor.vector_space;
    var space: @import("../vectors.zig").Space = .{ .id = raw.id, .dimensions = raw.dimensions, .mode = .caller };
    const pool: payload.Pool = .{ .capacity = wire.descriptor.capacity, .vector_space = space };
    pool.validate() catch return error.CorruptStorage;
    @import("../validation.zig").poolId(wire.pool_id) catch return error.CorruptStorage;
    if (raw.mode.len == 0 or !(std.ascii.isAlphabetic(raw.mode[0]) or raw.mode[0] == '_')) return error.CorruptStorage;
    for (raw.mode) |c| if (!std.ascii.isAlphanumeric(c) and c != '_') return error.CorruptStorage;
    space.mode = std.meta.stringToEnum(@TypeOf(space.mode), raw.mode) orelse return error.UnsupportedStorage;
    return .{ .format_version = wire.format_version, .pool_id = wire.pool_id, .descriptor = .{ .capacity = pool.capacity, .vector_space = space }, .incarnation = wire.incarnation };
}

/// The effect of the stored body `bytes` (a checkpoint row). `a` is an arena: the parsed JSON
/// and the decoded content live in it as long as the effect.
pub fn decodeRow(a: std.mem.Allocator, bytes: []const u8) !Effect {
    const parts = try @import("../storage/body.zig").split(bytes);
    const parsed = try json.parse(a, parts.json);
    return decode(parsed.arena.allocator(), parsed.value, parts.attachment);
}

pub const validateOrigin = @import("effect_auth.zig").validate;

pub fn poolName(effect: Effect) ?[]const u8 {
    return switch (effect) {
        .memory_expire => |expiry| expiry.candidate.pool_id,
        .outbox_entry => |item| item.entry.pool_id,
        .outbox_ack, .outbox_meta => null,
        inline else => |item| item.pool_id,
    };
}

/// The stored JSON and attachment of an effect, owned by `a`.
pub fn encoded(a: std.mem.Allocator, value: Effect) !@import("stored.zig").Encoded {
    return switch (value) {
        .memory_put => |item| @import("stored.zig").encode(a, item.pool_id, item.record),
        .experience_put => |item| @import("stored_experience.zig").encode(a, item),
        .zone_warm => |item| @import("stored.zig").encodeWarm(a, item.pool_id, item.demoted_at_us, item.record),
        inline else => |item| .{ .json = try @import("../protocol/output.zig").encode(a, item, json.max_bytes), .attachment = try a.alloc(u8, 0) },
    };
}

/// The stored body of an effect, as a checkpoint row holds it.
pub fn row(a: std.mem.Allocator, value: Effect) ![]u8 {
    const parts = try encoded(a, value);
    defer parts.deinit(a);
    return @import("../storage/body.zig").encode(a, .{ .json = parts.json, .attachment = parts.attachment });
}

pub fn key(buffer: []u8, value: Effect) ![]const u8 {
    return switch (value) {
        .pool_put => |pool| std.fmt.bufPrint(buffer, "\x00{s}", .{pool.pool_id}),
        .memory_put => |memory| memoryKey(buffer, memory.pool_id, try model.positive(memory.record.memory.memory_id)),
        .pool_incarnation => |inc| std.fmt.bufPrint(buffer, "\x02{s}", .{inc.pool_id}),
        .session_state => |s| sessionKey(buffer, s.pool_id, s.session),
        .outbox_entry => |o| outboxKey(buffer, o.entry.outbox_seq),
        .outbox_meta => "\x05ack",
        .zone_warm => |w| zoneKey(buffer, 6, w.pool_id, try model.positive(w.record.memory.memory_id)),
        .zone_cold => |c| zoneKey(buffer, 7, c.pool_id, try model.positive(c.memory_id)),
        else => error.CorruptStorage,
    };
}

pub fn memoryKey(buffer: []u8, pool: []const u8, id: u64) ![]const u8 {
    return zoneKey(buffer, 1, pool, id);
}

pub fn zoneKey(buffer: []u8, tag: u8, pool: []const u8, id: u64) ![]const u8 {
    if (buffer.len < pool.len + 10) return error.Capacity;
    buffer[0] = tag;
    @memcpy(buffer[1..][0..pool.len], pool);
    buffer[1 + pool.len] = 0;
    std.mem.writeInt(u64, buffer[pool.len + 2 ..][0..8], id, .big);
    return buffer[0 .. pool.len + 10];
}

pub fn sessionKey(buffer: []u8, pool: []const u8, session: payload.Session) ![]const u8 {
    return std.fmt.bufPrint(buffer, "\x03{s}\x00{s}\x00{s}", .{ pool, @tagName(session.kind), session.id });
}

pub fn outboxKey(buffer: []u8, seq: u64) ![]const u8 {
    if (buffer.len < 9) return error.Capacity;
    buffer[0] = 4;
    std.mem.writeInt(u64, buffer[1..9], seq, .big);
    return buffer[0..9];
}
