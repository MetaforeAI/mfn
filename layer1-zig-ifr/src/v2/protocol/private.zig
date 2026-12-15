//! Strict UID-private lifecycle DTOs validated through the public envelope shape.
const std = @import("std");
const json = @import("json.zig");
pub const Expire = struct { candidate: @import("../lifecycle.zig").ExpiryCandidate };
/// Private cosine recall over caller-supplied vectors.
pub const Nearest = struct {
    embedding: @import("../record.zig").Embedding,
    limit: usize,
    minimum_score: f64 = 0,
    tags: []const []const u8 = &.{},
    since_us: ?u64 = null,
    until_us: ?u64 = null,
    pub const validate = validateNearest;
};

/// Private contextual cosine recall over unit-normalized f16 context vectors.
pub const NearestContext = struct {
    embedding: @import("../record.zig").Embedding,
    limit: usize,
    minimum_score: f64 = 0,
    tags: []const []const u8 = &.{},
    delta_lambda: f64 = 0,
    since_us: ?u64 = null,
    until_us: ?u64 = null,
    pub const validate = validateNearestContext;
};

/// Private hybrid lexical and identifier recall over stored content.
pub const Lexical = struct {
    query: []const u8,
    tags: []const []const u8 = &.{},
    limit: usize,
    min_bm25: f64 = 7.5,
    min_coverage: f64 = 0.55,
    since_us: ?u64 = null,
    until_us: ?u64 = null,
    pub const validate = validateLexical;
};

fn validateNearest(self: Nearest) !void {
    const valid = @import("../validation.zig");
    try valid.topK(self.limit);
    try valid.tags(self.tags);
    try valid.identifier(self.embedding.space_id);
    _ = try @import("../vectors.zig").norm(self.embedding.values);
    if (!std.math.isFinite(self.minimum_score) or self.minimum_score < -1 or self.minimum_score > 1) return error.InvalidSearch;
    try @import("zone.zig").validWindow(self.since_us, self.until_us);
}

fn validateNearestContext(self: NearestContext) !void {
    const valid = @import("../validation.zig");
    try valid.topK(self.limit);
    try valid.tags(self.tags);
    try valid.identifier(self.embedding.space_id);
    _ = try @import("../vectors.zig").norm(self.embedding.values);
    if (!std.math.isFinite(self.minimum_score) or self.minimum_score < -1 or self.minimum_score > 1) return error.InvalidSearch;
    if (!std.math.isFinite(self.delta_lambda) or self.delta_lambda < 0 or self.delta_lambda > 1) return error.InvalidSearch;
    try @import("zone.zig").validWindow(self.since_us, self.until_us);
}

fn validateLexical(self: Lexical) !void {
    const valid = @import("../validation.zig");
    try valid.topK(self.limit);
    try valid.tags(self.tags);
    if (self.query.len == 0 or self.query.len > 8192) return error.InvalidSearch;
    if (!std.math.isFinite(self.min_bm25) or self.min_bm25 < 0.0) return error.InvalidSearch;
    if (!std.math.isFinite(self.min_coverage) or self.min_coverage < 0.0 or self.min_coverage > 1.0) return error.InvalidSearch;
    try @import("zone.zig").validWindow(self.since_us, self.until_us);
}

pub fn sanitize(a: std.mem.Allocator, source: anytype) !@TypeOf(source) {
    if (try @import("zone.zig").sanitize(a, source)) |mapped| return mapped;
    if (try sanitizeExperience(a, source)) |mapped| return mapped;
    var result = source;
    // Check private exact-search envelopes as pooled reads; never advertise a public search.
    if (std.mem.eql(u8, source.operation, "internal.memory.search")) {
        try (try json.typed(@import("payload.zig").Search, a, source.payload)).validate();
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    // internal.memory.nearest likewise uses the pooled read envelope of
    // pool.get; the payload is validated here and decoded again at dispatch.
    if (std.mem.eql(u8, source.operation, "internal.memory.nearest")) {
        try (try json.typed(Nearest, a, source.payload)).validate();
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    if (std.mem.eql(u8, source.operation, "internal.memory.nearest_context")) {
        try (try json.typed(NearestContext, a, source.payload)).validate();
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    if (std.mem.eql(u8, source.operation, "internal.memory.lexical")) {
        try (try json.typed(Lexical, a, source.payload)).validate();
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    const id = if (std.mem.eql(u8, source.operation, "internal.memory.inspect")) blk: {
        const reference = try json.typed(@import("payload.zig").Ref, a, source.payload);
        result.operation = "memory.peek";
        break :blk reference.memory_id;
    } else if (std.mem.eql(u8, source.operation, "internal.memory.expire")) blk: {
        const value = try json.typed(Expire, a, source.payload);
        try value.candidate.validate();
        if (value.candidate.provenance.layer != 1 or source.pool_id == null or !std.mem.eql(u8, source.pool_id.?, value.candidate.pool_id)) return error.InvalidPayload;
        result.operation = "memory.delete";
        break :blk value.candidate.memory_id;
    } else return source;
    var object: std.json.ObjectMap = .{};
    try object.put(a, "memory_id", .{ .string = id });
    result.payload = .{ .object = object };
    return result;
}

fn sanitizeExperience(a: std.mem.Allocator, source: anytype) !?@TypeOf(source) {
    const p = @import("payload.zig");
    var result = source;
    if (std.mem.eql(u8, source.operation, "internal.pool.inspect")) {
        _ = try json.typed(p.Empty, a, source.payload);
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    if (std.mem.eql(u8, source.operation, "internal.session.recent")) {
        try (try json.typed(p.SessionRecent, a, source.payload)).validate();
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    if (std.mem.eql(u8, source.operation, "internal.memory.recent")) {
        try (try json.typed(p.MemoryRecent, a, source.payload)).validate();
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    if (std.mem.eql(u8, source.operation, "internal.outbox.scan")) {
        try (try json.typed(p.OutboxScan, a, source.payload)).validate();
        result.operation = "ping";
        result.payload = .{ .object = .{} };
        return result;
    }
    if (std.mem.eql(u8, source.operation, "experience.replicate")) {
        try (try json.typed(p.ExperienceReplicate, a, source.payload)).validate();
        return try sanitizePooledMutation(a, source);
    }
    if (!std.mem.eql(u8, source.operation, "internal.outbox.ack")) return null;
    if (source.pool_id != null) return error.InvalidScope;
    _ = try json.typed(p.OutboxAck, a, source.payload);
    result.pool_id = "outbox";
    return try sanitizePooledMutation(a, result);
}

fn sanitizePooledMutation(a: std.mem.Allocator, source: anytype) !@TypeOf(source) {
    var result = source;
    result.operation = "memory.delete";
    var object: std.json.ObjectMap = .{};
    try object.put(a, "memory_id", .{ .string = "1" });
    result.payload = .{ .object = object };
    return result;
}
