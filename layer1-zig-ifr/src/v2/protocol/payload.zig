const std = @import("std");
const record = @import("../record.zig");
const valid = @import("../validation.zig");
const vectors = @import("../vectors.zig");
pub const Empty = struct {};
pub const Retention = struct { pinned: bool = false, expires_at_us: ?u64 = null };
pub const Pool = struct {
    vector_space: ?vectors.Space = null,
    capacity: usize,
    pub fn validate(self: Pool) !void {
        if (self.capacity == 0) return error.InvalidCapacity;
        try (self.vector_space orelse vectors.default_space).validate();
    }
};
pub const Descriptor = struct { vector_space: vectors.Space, capacity: usize };
pub const Page = struct { after: ?[]const u8 = null, top_k: usize = 10 };
pub const Ref = struct { memory_id: []const u8 };
pub const Operation = struct { operation_id: []const u8 };
pub const Lease = struct { lease_id: []const u8 };
pub const Put = struct {
    memory_id: []const u8,
    content: []const u8,
    embedding: ?record.Embedding = null,
    tags: []const []const u8 = &.{},
    metadata: std.json.ArrayHashMap([]const u8) = .{},
    retention: Retention = .{},
    pub const validate = validatePut;
};
pub const SessionKind = enum { chat, room, scene, feed };
pub const Session = struct {
    kind: SessionKind,
    id: []const u8,
    pub fn validate(self: Session) !void {
        try valid.identifier(self.id);
    }
};
pub const ExperiencePut = struct {
    experience_id: ?[]const u8 = null,
    intent_hash: ?[]const u8 = null,
    session: Session,
    occurred_at_us: u64,
    pool_incarnation: ?u64 = null,
    predecessor_memory_id: ?[]const u8 = null,
    memories: []const Put,
    pub const validate = validateExperience;
};
pub const SessionRecent = struct {
    session: Session,
    limit: usize = 16,
    pub fn validate(self: SessionRecent) !void {
        try self.session.validate();
        if (self.limit == 0 or self.limit > 64) return error.InvalidLimit;
    }
};
pub const MemoryRecent = struct {
    limit: usize = 64,
    pub fn validate(self: MemoryRecent) !void {
        if (self.limit == 0 or self.limit > 256) return error.InvalidLimit;
    }
};
pub const OutboxScan = struct {
    after_seq: u64 = 0,
    limit: usize = 64,
    pub fn validate(self: OutboxScan) !void {
        try valid.topK(self.limit);
    }
};
pub const OutboxAck = struct { up_to_seq: u64 };
/// Private exact search on stored content. Vector lookup has its own payload.
pub const Search = struct {
    query: []const u8,
    tags: []const []const u8 = &.{},
    top_k: usize = 10,
    pub const validate = validateSearch;
};

fn validatePut(self: Put) !void {
    _ = try record.positive(self.memory_id);
    if (self.content.len == 0) return error.InvalidMemory;
    try valid.tags(self.tags);
    try valid.metadata(self.metadata);
    try valid.retention(.{ .pinned = self.retention.pinned, .expires_at_us = self.retention.expires_at_us });
    if (self.embedding) |embedding| {
        try valid.identifier(embedding.space_id);
        _ = try vectors.norm(embedding.values);
    }
}

pub fn validIntentHash(opt: ?[]const u8) bool {
    const text = opt orelse return true;
    if (text.len != 64) return false;
    for (text) |byte| {
        const digit = byte >= '0' and byte <= '9';
        const lower = byte >= 'a' and byte <= 'f';
        if (!digit and !lower) return false;
    }
    return true;
}

fn validateExperience(self: ExperiencePut) !void {
    if (self.experience_id) |id| try valid.identifier(id);
    if (!validIntentHash(self.intent_hash)) return error.InvalidPayload;
    try self.session.validate();
    if (self.occurred_at_us == 0) return error.InvalidPayload;
    if (self.pool_incarnation) |inc| if (inc == 0) return error.InvalidPayload;
    if (self.predecessor_memory_id) |pred| _ = try record.positive(pred);
    if (self.memories.len == 0 or self.memories.len > 4) return error.InvalidPayload;
    var seen: [4]u64 = undefined;
    for (self.memories, 0..) |item, index| {
        try item.validate();
        if (item.embedding == null) return error.MissingVector;
        const id = try record.positive(item.memory_id);
        if (containsId(seen[0..index], id)) return error.InvalidPayload;
        seen[index] = id;
    }
}

fn containsId(ids: []const u64, target: u64) bool {
    for (ids) |id| if (id == target) return true;
    return false;
}

fn validateSearch(self: Search) !void {
    try valid.topK(self.top_k);
    try valid.tags(self.tags);
    if (self.query.len == 0) return error.InvalidSearch;
}
