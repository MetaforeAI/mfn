//! Canonical records held by the store and receipt fields exposed by its reads.
const std = @import("std");
const Session = @import("protocol/payload.zig").Session;
pub const Invalid = error.InvalidRecord;
pub const ReceiptState = enum { accepted, committed, failed, unknown, expired };
/// `unobserved`: a no-touch read (memory.peek) that never offers telemetry.
pub const TelemetryAdmission = enum { admitted, saturated, contended, paused, closed, unobserved };
pub const ReceiptIdentity = struct {
    store_generation: []const u8,
    writer_epoch: []const u8,
    sequence: u64,
    operation_id: []const u8,

    pub fn validate(self: ReceiptIdentity) !void {
        try uuid(self.store_generation, false);
        try uuid(self.writer_epoch, false);
        try uuid(self.operation_id, true);
        if (self.sequence == 0) return Invalid;
    }
};
pub const Provenance = struct {
    layer: u8,
    receipt: ReceiptIdentity,

    pub fn validate(self: Provenance, revision: []const u8) !void {
        try self.receipt.validate();
        if (self.layer < 1 or self.layer > 5 or try positive(revision) != self.receipt.sequence) return Invalid;
    }
};
pub const Attention = struct {
    activation: f64,
    updated_at_us: u64,
    half_life_us: u64,
    pub const jsonStringify = @import("protocol/numbers.zig").attention;
};
pub const Retention = struct { pinned: bool, expires_at_us: ?u64 };
pub const Embedding = struct {
    space_id: []const u8,
    values: []const f32,
    pub const jsonStringify = @import("protocol/numbers.zig").embedding;
};
pub const Memory = struct {
    memory_id: []const u8,
    content: []const u8,
    embedding: Embedding,
    tags: []const []const u8,
    metadata: std.json.ArrayHashMap([]const u8),
    retention: Retention,
    context_embedding: ?Embedding = null,
    pub const jsonStringify = stringifyMemory;
};
pub const Durability = struct { content: ReceiptState, telemetry: ReceiptState };
pub const Canonical = struct {
    format_version: u8,
    content_revision: []const u8,
    provenance: Provenance,
    memory: Memory,
    created_at_us: u64,
    occurred_at_us: u64,
    last_accessed_at_us: u64,
    access_count: u64,
    attention: Attention,
    telemetry_receipt: ReceiptIdentity,
    session: ?Session = null,
    pub fn validate(self: Canonical) !void {
        try validateCanonical(self);
    }
    pub fn jsonParseFromValue(a: std.mem.Allocator, source: std.json.Value, options: std.json.ParseOptions) std.json.ParseFromValueError!Canonical {
        return parseCanonical(a, source, options);
    }
    pub const jsonStringify = stringifyCanonical;
};
const WireCanonical = struct {
    format_version: u8,
    content_revision: []const u8,
    provenance: Provenance,
    memory: Memory,
    created_at_us: u64,
    occurred_at_us: ?u64 = null,
    last_accessed_at_us: u64,
    access_count: u64,
    attention: Attention,
    telemetry_receipt: ReceiptIdentity,
    session: ?Session = null,
};
fn parseCanonical(a: std.mem.Allocator, source: std.json.Value, options: std.json.ParseOptions) std.json.ParseFromValueError!Canonical {
    if (source != .object) return error.UnexpectedToken;
    if (source.object.get("occurred_at_us")) |raw| if (raw == .null) return error.UnexpectedToken;
    const wire = try std.json.parseFromValueLeaky(WireCanonical, a, source, options);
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
        if (comptime !std.mem.eql(u8, field.name, "context_embedding")) {
            try s.objectField(field.name);
            try s.write(@field(self, field.name));
        }
    }
    if (self.context_embedding) |ctx| {
        try s.objectField("context_embedding");
        try s.write(ctx);
    }
    try s.endObject();
}
fn stringifyCanonical(self: Canonical, s: *std.json.Stringify) !void {
    try s.beginObject();
    inline for (@typeInfo(Canonical).@"struct".fields) |field| {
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
fn validateCanonical(self: Canonical) !void {
    try self.provenance.validate(self.content_revision);
    try self.telemetry_receipt.validate();
    _ = try positive(self.memory.memory_id);
    if (self.format_version != 1 or self.memory.content.len == 0) return Invalid;
    if (!std.ascii.eqlIgnoreCase(self.telemetry_receipt.store_generation, self.provenance.receipt.store_generation)) return Invalid;
    if (self.telemetry_receipt.sequence < self.provenance.receipt.sequence or self.last_accessed_at_us < self.created_at_us) return Invalid;
    const source = self.provenance.receipt;
    if (self.telemetry_receipt.sequence == source.sequence and !sameIdentity(self.telemetry_receipt, source)) return Invalid;
    if (self.telemetry_receipt.sequence > source.sequence and std.ascii.eqlIgnoreCase(self.telemetry_receipt.operation_id, source.operation_id)) return Invalid;
    if (self.attention.half_life_us == 0 or !std.math.isFinite(self.attention.activation)) return Invalid;
    if (self.attention.activation < 0 or self.attention.activation > 1) return Invalid;
    try @import("validation.zig").tags(self.memory.tags);
    try @import("validation.zig").metadata(self.memory.metadata);
    try @import("validation.zig").retention(self.memory.retention);
    if (self.session) |session| try session.validate();
    try vector(self.memory.embedding);
    if (self.memory.context_embedding) |ctx| try vector(ctx);
}

fn sameIdentity(left: ReceiptIdentity, right: ReceiptIdentity) bool {
    return left.sequence == right.sequence and std.ascii.eqlIgnoreCase(left.store_generation, right.store_generation) and
        std.ascii.eqlIgnoreCase(left.writer_epoch, right.writer_epoch) and std.ascii.eqlIgnoreCase(left.operation_id, right.operation_id);
}

pub fn positive(text: []const u8) !u64 {
    if (text.len == 0 or text.len > 20 or text[0] < '1' or text[0] > '9') return Invalid;
    for (text) |byte| if (byte < '0' or byte > '9') return Invalid;
    return std.fmt.parseInt(u64, text, 10) catch Invalid;
}

pub fn uuid(text: []const u8, operation: bool) !void {
    if (text.len != 36) return Invalid;
    var nonzero = false;
    for (text, 0..) |byte, index| {
        if (index == 8 or index == 13 or index == 18 or index == 23) {
            if (byte != '-') return Invalid;
        } else {
            if (!std.ascii.isHex(byte)) return Invalid;
            nonzero = nonzero or byte != '0';
        }
    }
    if (!nonzero) return Invalid;
    if (operation and (text[14] != '7' or std.mem.indexOfScalar(u8, "89abAB", text[19]) == null)) return Invalid;
}

fn vector(embedding: Embedding) !void {
    try @import("validation.zig").identifier(embedding.space_id);
    if (embedding.space_id.len == 0 or embedding.space_id.len > 128 or embedding.values.len == 0 or embedding.values.len > 8192) return Invalid;
    var norm: f64 = 0;
    for (embedding.values) |value| {
        if (!std.math.isFinite(value)) return Invalid;
        norm += @as(f64, value) * @as(f64, value);
    }
    if (norm == 0 or !std.math.isFinite(norm)) return Invalid;
}
