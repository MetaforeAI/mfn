//! Stored format 2 codec for atomic `experience_put` effects (1..4 compressed records + LE f32 vectors).
const std = @import("std");
const model = @import("../record.zig");
const payload = @import("../protocol/payload.zig");
const deflate = @import("../storage/deflate.zig");
const stored = @import("stored.zig");
const effect = @import("effect.zig");

pub const Wire = struct {
    format_version: u8 = stored.format_version,
    kind: enum { experience_put } = .experience_put,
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
    records: []const stored.Record,

    pub const jsonStringify = stringifyWire;
};

fn isOriginField(name: []const u8) bool {
    return std.mem.eql(u8, name, "origin_node_id") or std.mem.eql(u8, name, "origin_seq");
}

fn stringifyWire(self: Wire, s: *std.json.Stringify) !void {
    try s.beginObject();
    inline for (@typeInfo(Wire).@"struct".fields) |field| {
        if (comptime !isOriginField(field.name)) {
            try s.objectField(field.name);
            try s.write(@field(self, field.name));
        }
    }
    if (self.origin_node_id) |node| {
        try s.objectField("origin_node_id");
        try s.write(node);
    }
    if (self.origin_seq) |seq| {
        try s.objectField("origin_seq");
        try s.write(seq);
    }
    try s.endObject();
}

pub fn encode(a: std.mem.Allocator, exp: effect.ExperiencePut) !stored.Encoded {
    if (exp.records.len == 0 or exp.records.len > 4) return error.InvalidPayload;
    if (!payload.validIntentHash(exp.intent_hash) or !payload.validOrigin(exp.origin_node_id, exp.origin_seq)) return error.InvalidPayload;
    var compressed: [4]?[]u8 = @splat(null);
    defer for (compressed) |buf| if (buf) |bytes| a.free(bytes);
    var kept: [4][]const u8 = undefined;
    var shells: [4]stored.Record = undefined;
    var total_bytes: usize = 0;
    for (exp.records, 0..) |rec, idx| {
        const content = rec.memory.content;
        compressed[idx] = try deflate.compress(a, content);
        kept[idx] = compressed[idx] orelse content;
        const header: stored.Content = .{
            .encoding = if (compressed[idx] == null) .raw else .deflate,
            .length = content.len,
            .stored_length = kept[idx].len,
            .crc32 = std.hash.Crc32.hash(content),
        };
        shells[idx] = stored.shell(rec, header);
        const vec_bytes = try std.math.mul(usize, rec.memory.embedding.values.len, 4);
        const ctx_bytes = try stored.contextBytes(rec.memory.context_embedding);
        const part = try std.math.add(usize, try std.math.add(usize, kept[idx].len, vec_bytes), ctx_bytes);
        total_bytes = try std.math.add(usize, total_bytes, part);
    }
    const attachment = try packAttachment(a, exp.records, kept[0..exp.records.len], total_bytes);
    errdefer a.free(attachment);
    const wire: Wire = .{
        .pool_id = exp.pool_id,
        .pool_incarnation = exp.pool_incarnation,
        .experience_id = exp.experience_id,
        .operation_id = exp.operation_id,
        .intent_hash = exp.intent_hash,
        .origin_node_id = exp.origin_node_id,
        .origin_seq = exp.origin_seq,
        .session = exp.session,
        .occurred_at_us = exp.occurred_at_us,
        .predecessor_memory_id = exp.predecessor_memory_id,
        .session_head = exp.session_head,
        .outbox_seq = exp.outbox_seq,
        .previous = exp.previous,
        .records = shells[0..exp.records.len],
    };
    const json_bytes = try @import("../protocol/output.zig").encode(a, wire, @import("../protocol/json.zig").max_bytes);
    return .{ .json = json_bytes, .attachment = attachment };
}

fn packAttachment(a: std.mem.Allocator, records: []const model.Canonical, kept: []const []const u8, total: usize) ![]u8 {
    const out = try a.alloc(u8, total);
    errdefer a.free(out);
    var offset: usize = 0;
    for (records, kept) |rec, bytes| {
        @memcpy(out[offset..][0..bytes.len], bytes);
        offset += bytes.len;
        for (rec.memory.embedding.values) |val| {
            std.mem.writeInt(u32, out[offset..][0..4], @bitCast(val), .little);
            offset += 4;
        }
        if (rec.memory.context_embedding) |ctx| {
            const ctx_len = ctx.values.len * 2;
            try @import("../vectors.zig").encodeF16Unit(a, ctx.values, out[offset..][0..ctx_len]);
            offset += ctx_len;
        }
    }
    return out;
}

pub fn decode(a: std.mem.Allocator, value: std.json.Value, attachment: []const u8) !effect.ExperiencePut {
    const wire = try @import("../protocol/json.zig").typed(Wire, a, value);
    if (wire.format_version != stored.format_version) return error.UnsupportedStorage;
    try validateWire(wire, attachment.len);
    const records = try a.alloc(model.Canonical, wire.records.len);
    var offset: usize = 0;
    for (wire.records, 0..) |rec, idx| {
        records[idx] = try decodeRecord(a, rec, attachment, &offset);
    }
    return .{
        .pool_id = wire.pool_id,
        .pool_incarnation = wire.pool_incarnation,
        .experience_id = wire.experience_id,
        .operation_id = wire.operation_id,
        .intent_hash = wire.intent_hash,
        .origin_node_id = wire.origin_node_id,
        .origin_seq = wire.origin_seq,
        .session = wire.session,
        .occurred_at_us = wire.occurred_at_us,
        .predecessor_memory_id = wire.predecessor_memory_id,
        .session_head = wire.session_head,
        .outbox_seq = wire.outbox_seq,
        .previous = wire.previous,
        .records = records,
    };
}

fn validateWire(wire: Wire, attachment_len: usize) !void {
    if (wire.records.len == 0 or wire.records.len > 4) return error.CorruptStorage;
    if (wire.pool_incarnation == 0 or wire.session_head == 0 or wire.outbox_seq == 0) return error.CorruptStorage;
    if (wire.occurred_at_us == 0 or wire.previous.len > 3) return error.CorruptStorage;
    wire.session.validate() catch return error.CorruptStorage;
    @import("../validation.zig").identifier(wire.experience_id) catch return error.CorruptStorage;
    model.uuid(wire.operation_id, true) catch return error.CorruptStorage;
    if (!payload.validIntentHash(wire.intent_hash) or !payload.validOrigin(wire.origin_node_id, wire.origin_seq)) return error.CorruptStorage;
    var expected: usize = 0;
    for (wire.records) |rec| {
        const header = rec.memory.content;
        const vec = rec.memory.embedding;
        if (header.length == 0 or header.length > deflate.max_content_bytes) return error.CorruptStorage;
        if (vec.dimensions == 0 or vec.dimensions > 8192) return error.CorruptStorage;
        const vec_bytes: usize = @intCast(vec.dimensions * 4);
        const ctx_bytes = try stored.storedContextBytes(rec.memory.context_vector);
        const kept_bytes: usize = std.math.cast(usize, header.stored_length) orelse return error.CorruptStorage;
        const base = std.math.add(usize, kept_bytes, vec_bytes) catch return error.CorruptStorage;
        const part = std.math.add(usize, base, ctx_bytes) catch return error.CorruptStorage;
        expected = std.math.add(usize, expected, part) catch return error.CorruptStorage;
    }
    if (expected != attachment_len) return error.CorruptStorage;
}

fn decodeRecord(a: std.mem.Allocator, rec: stored.Record, attachment: []const u8, offset: *usize) !model.Canonical {
    const header = rec.memory.content;
    const vec = rec.memory.embedding;
    const kept_len: usize = @intCast(header.stored_length);
    const kept = attachment[offset.*..][0..kept_len];
    offset.* += kept_len;
    const content = switch (header.encoding) {
        .raw => if (header.stored_length == header.length) try a.dupe(u8, kept) else return error.CorruptStorage,
        .deflate => if (header.stored_length < header.length) try deflate.inflate(a, kept, header.length) else return error.CorruptStorage,
    };
    errdefer a.free(content);
    if (std.hash.Crc32.hash(content) != header.crc32) return error.CorruptStorage;
    const dims: usize = @intCast(vec.dimensions);
    const values = try a.alloc(f32, dims);
    errdefer a.free(values);
    for (values) |*slot| {
        slot.* = @bitCast(std.mem.readInt(u32, attachment[offset.*..][0..4], .little));
        offset.* += 4;
    }
    const ctx_len = try stored.storedContextBytes(rec.memory.context_vector);
    const ctx_raw = attachment[offset.*..][0..ctx_len];
    offset.* += ctx_len;
    const ctx_emb = try stored.decodeContextF16(a, rec.memory.context_vector, ctx_raw);
    return stored.canonicalOf(rec, content, .{ .space_id = vec.space_id, .values = values }, ctx_emb);
}
