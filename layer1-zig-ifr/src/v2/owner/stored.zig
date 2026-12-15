//! The stored form of a `memory_put` effect (format 2), written to the journal and to checkpoint
//! rows. The JSON keeps every canonical field except the content and the embedding values; those
//! go to the body's binary attachment: the stored content bytes, then the embedding as
//! little-endian f32. Content is raw DEFLATE when that is smaller than the content, else raw.
//! In memory the record stays `record.Canonical`, uncompressed.
const std = @import("std");
const model = @import("../record.zig");
const payload = @import("../protocol/payload.zig");
const deflate = @import("../storage/deflate.zig");
pub const format_version: u8 = 2;
pub const Encoding = enum { raw, deflate };
/// `length` and `crc32` describe the original content; `stored_length` the bytes kept for it.
pub const Content = struct { encoding: Encoding, length: u64, stored_length: u64, crc32: u32 };
pub const Vector = struct { space_id: []const u8, dimensions: u64 };
pub const ContextVector = struct { space_id: []const u8, dimensions: u64, encoding: enum { f16 } = .f16 };
pub const Memory = struct {
    memory_id: []const u8,
    content: Content,
    embedding: Vector,
    tags: []const []const u8,
    metadata: std.json.ArrayHashMap([]const u8),
    retention: model.Retention,
    context_vector: ?ContextVector = null,
    pub const jsonStringify = stringifyMemory;
};
pub const Record = struct {
    format_version: u8,
    content_revision: []const u8,
    provenance: model.Provenance,
    memory: Memory,
    created_at_us: u64,
    occurred_at_us: u64,
    last_accessed_at_us: u64,
    access_count: u64,
    attention: model.Attention,
    telemetry_receipt: model.ReceiptIdentity,
    session: ?payload.Session = null,
    pub fn jsonParseFromValue(a: std.mem.Allocator, source: std.json.Value, options: std.json.ParseOptions) std.json.ParseFromValueError!Record {
        return parseRecord(a, source, options);
    }
    pub const jsonStringify = stringifyRecord;
};
const WireRecord = struct {
    format_version: u8,
    content_revision: []const u8,
    provenance: model.Provenance,
    memory: Memory,
    created_at_us: u64,
    occurred_at_us: ?u64 = null,
    last_accessed_at_us: u64,
    access_count: u64,
    attention: model.Attention,
    telemetry_receipt: model.ReceiptIdentity,
    session: ?payload.Session = null,
};
fn parseRecord(a: std.mem.Allocator, source: std.json.Value, options: std.json.ParseOptions) std.json.ParseFromValueError!Record {
    if (source != .object) return error.UnexpectedToken;
    if (source.object.get("occurred_at_us")) |raw| if (raw == .null) return error.UnexpectedToken;
    const wire = try std.json.parseFromValueLeaky(WireRecord, a, source, options);
    return .{
        .format_version = wire.format_version,
        .content_revision = wire.content_revision,
        .provenance = wire.provenance,
        .memory = wire.memory,
        .created_at_us = wire.created_at_us,
        .occurred_at_us = wire.occurred_at_us orelse wire.created_at_us,
        .last_accessed_at_us = wire.last_accessed_at_us,
        .access_count = wire.access_count,
        .attention = wire.attention,
        .telemetry_receipt = wire.telemetry_receipt,
        .session = wire.session,
    };
}
fn stringifyMemory(self: Memory, s: *std.json.Stringify) !void {
    try s.beginObject();
    inline for (@typeInfo(Memory).@"struct".fields) |field| {
        if (comptime !std.mem.eql(u8, field.name, "context_vector")) {
            try s.objectField(field.name);
            try s.write(@field(self, field.name));
        }
    }
    if (self.context_vector) |cv| {
        try s.objectField("context_vector");
        try s.write(cv);
    }
    try s.endObject();
}
fn stringifyRecord(self: Record, s: *std.json.Stringify) !void {
    try s.beginObject();
    inline for (@typeInfo(Record).@"struct".fields) |field| {
        if (comptime !std.mem.eql(u8, field.name, "session")) {
            try s.objectField(field.name);
            try s.write(@field(self, field.name));
        }
    }
    if (self.session) |session| {
        try s.objectField("session");
        try s.write(session);
    }
    try s.endObject();
}
pub const Put = struct { format_version: u8 = format_version, kind: enum { memory_put } = .memory_put, pool_id: []const u8, record: Record };
pub const WarmPut = struct { format_version: u8 = format_version, kind: enum { zone_warm } = .zone_warm, pool_id: []const u8, demoted_at_us: u64, record: Record };
/// A stored put: its JSON object and its attachment, both owned by the caller's allocator.
pub const Encoded = struct {
    json: []u8,
    attachment: []u8,
    pub fn deinit(self: Encoded, a: std.mem.Allocator) void {
        a.free(self.json);
        a.free(self.attachment);
    }
};

pub fn contextBytes(opt: ?model.Embedding) !usize {
    const ctx = opt orelse return 0;
    if (ctx.values.len == 0 or ctx.values.len > 8192) return error.InvalidVector;
    return ctx.values.len * 2;
}

pub fn storedContextBytes(opt: ?ContextVector) !usize {
    const cv = opt orelse return 0;
    @import("../validation.zig").identifier(cv.space_id) catch return error.CorruptStorage;
    if (cv.dimensions == 0 or cv.dimensions > 8192 or cv.encoding != .f16) return error.CorruptStorage;
    return @intCast(cv.dimensions * 2);
}

pub fn decodeContextF16(a: std.mem.Allocator, opt: ?ContextVector, raw: []const u8) !?model.Embedding {
    const cv = opt orelse return if (raw.len == 0) null else error.CorruptStorage;
    const dims: usize = @intCast(cv.dimensions);
    if (raw.len != dims * 2) return error.CorruptStorage;
    const out = try a.alloc(f32, dims);
    errdefer a.free(out);
    @import("../manifold/quant.zig").decodeF16Row(raw, out) catch return error.CorruptStorage;
    _ = @import("../vectors.zig").norm(out) catch return error.CorruptStorage;
    return .{ .space_id = cv.space_id, .values = out };
}

pub fn encode(a: std.mem.Allocator, pool_id: []const u8, canonical: model.Canonical) !Encoded {
    const built = try buildAttachment(a, canonical);
    errdefer a.free(built.attachment);
    const put: Put = .{ .pool_id = pool_id, .record = shell(canonical, built.header) };
    const json = try @import("../protocol/output.zig").encode(a, put, @import("../protocol/json.zig").max_bytes);
    return .{ .json = json, .attachment = built.attachment };
}

pub fn encodeWarm(a: std.mem.Allocator, pool_id: []const u8, demoted_at_us: u64, canonical: model.Canonical) !Encoded {
    const built = try buildAttachment(a, canonical);
    errdefer a.free(built.attachment);
    const put: WarmPut = .{ .pool_id = pool_id, .demoted_at_us = demoted_at_us, .record = shell(canonical, built.header) };
    const json = try @import("../protocol/output.zig").encode(a, put, @import("../protocol/json.zig").max_bytes);
    return .{ .json = json, .attachment = built.attachment };
}

fn buildAttachment(a: std.mem.Allocator, canonical: model.Canonical) !struct { header: Content, attachment: []u8 } {
    const content = canonical.memory.content;
    const values = canonical.memory.embedding.values;
    const ctx_bytes = try contextBytes(canonical.memory.context_embedding);
    const compressed = try deflate.compress(a, content);
    defer if (compressed) |bytes| a.free(bytes);
    const kept = compressed orelse content;
    const vec_bytes = try std.math.mul(usize, values.len, 4);
    const base = try std.math.add(usize, kept.len, vec_bytes);
    const total = try std.math.add(usize, base, ctx_bytes);
    const attachment = try a.alloc(u8, total);
    errdefer a.free(attachment);
    @memcpy(attachment[0..kept.len], kept);
    for (values, 0..) |value, index| std.mem.writeInt(u32, attachment[kept.len + index * 4 ..][0..4], @bitCast(value), .little);
    if (canonical.memory.context_embedding) |ctx| try @import("../vectors.zig").encodeF16Unit(a, ctx.values, attachment[base..total]);
    const header: Content = .{ .encoding = if (compressed == null) .raw else .deflate, .length = content.len, .stored_length = kept.len, .crc32 = std.hash.Crc32.hash(content) };
    return .{ .header = header, .attachment = attachment };
}

/// The canonical record of a stored put; content and embedding are allocated with `a`.
/// Every stated length is checked against the attachment before anything is allocated.
pub fn decode(a: std.mem.Allocator, value: std.json.Value, attachment: []const u8) !@import("effect.zig").MemoryPut {
    const put = try @import("../protocol/json.zig").typed(Put, a, value);
    if (put.format_version != format_version) return error.UnsupportedStorage;
    return .{ .pool_id = put.pool_id, .record = try decodeAttachment(a, put.record, attachment) };
}

pub fn decodeWarm(a: std.mem.Allocator, value: std.json.Value, attachment: []const u8) !@import("effect.zig").ZoneWarm {
    const put = try @import("../protocol/json.zig").typed(WarmPut, a, value);
    if (put.format_version != format_version) return error.UnsupportedStorage;
    return .{ .pool_id = put.pool_id, .demoted_at_us = put.demoted_at_us, .record = try decodeAttachment(a, put.record, attachment) };
}

fn decodeAttachment(a: std.mem.Allocator, rec: Record, attachment: []const u8) !model.Canonical {
    const header = rec.memory.content;
    const vector = rec.memory.embedding;
    if (header.length == 0 or header.length > deflate.max_content_bytes or vector.dimensions == 0 or vector.dimensions > 8192) return error.CorruptStorage;
    const ctx_bytes = try storedContextBytes(rec.memory.context_vector);
    const kept_len = std.math.cast(usize, header.stored_length) orelse return error.CorruptStorage;
    const base = std.math.add(usize, kept_len, @as(usize, @intCast(vector.dimensions * 4))) catch return error.CorruptStorage;
    const expected = std.math.add(usize, base, ctx_bytes) catch return error.CorruptStorage;
    if (expected != attachment.len) return error.CorruptStorage;
    const kept = attachment[0..kept_len];
    const content = switch (header.encoding) {
        .raw => if (header.stored_length == header.length) try a.dupe(u8, kept) else return error.CorruptStorage,
        .deflate => if (header.stored_length < header.length) try deflate.inflate(a, kept, header.length) else return error.CorruptStorage,
    };
    errdefer a.free(content);
    if (std.hash.Crc32.hash(content) != header.crc32) return error.CorruptStorage;
    const values = try a.alloc(f32, @intCast(vector.dimensions));
    errdefer a.free(values);
    for (values, 0..) |*slot, index| slot.* = @bitCast(std.mem.readInt(u32, attachment[kept_len + index * 4 ..][0..4], .little));
    const ctx_emb = try decodeContextF16(a, rec.memory.context_vector, attachment[base..expected]);
    return canonicalOf(rec, content, .{ .space_id = vector.space_id, .values = values }, ctx_emb);
}

pub fn shell(canonical: model.Canonical, content: Content) Record {
    var result: Record = undefined;
    inline for (@typeInfo(Record).@"struct".fields) |field| {
        if (comptime !std.mem.eql(u8, field.name, "memory")) @field(result, field.name) = @field(canonical, field.name);
    }
    const memory = canonical.memory;
    const cv: ?ContextVector = if (memory.context_embedding) |ctx| .{ .space_id = ctx.space_id, .dimensions = ctx.values.len, .encoding = .f16 } else null;
    result.memory = .{ .memory_id = memory.memory_id, .content = content, .embedding = .{ .space_id = memory.embedding.space_id, .dimensions = memory.embedding.values.len }, .tags = memory.tags, .metadata = memory.metadata, .retention = memory.retention, .context_vector = cv };
    return result;
}

pub fn canonicalOf(stored: Record, content: []const u8, embedding: model.Embedding, context_embedding: ?model.Embedding) model.Canonical {
    var result: model.Canonical = undefined;
    inline for (@typeInfo(model.Canonical).@"struct".fields) |field| {
        if (comptime !std.mem.eql(u8, field.name, "memory")) @field(result, field.name) = @field(stored, field.name);
    }
    const memory = stored.memory;
    result.memory = .{ .memory_id = memory.memory_id, .content = content, .embedding = embedding, .tags = memory.tags, .metadata = memory.metadata, .retention = memory.retention, .context_embedding = context_embedding };
    return result;
}
