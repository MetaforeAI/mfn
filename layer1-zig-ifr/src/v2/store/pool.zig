const std = @import("std");
const Budget = @import("budget.zig").Budget;
const Node = @import("node.zig").Node;
const lexical = @import("lexical.zig");
const vector_index = @import("vector_index.zig");
const context_index = @import("context_index.zig");
const zone_mod = @import("zone.zig");
const payload = @import("../protocol/payload.zig");
const vectors = @import("../vectors.zig");
pub const Pool = struct {
    id: []const u8,
    descriptor: payload.Descriptor,
    incarnation: u64 = 1,
    records: std.AutoHashMapUnmanaged(u64, *Node) = .empty,
    contents: std.AutoHashMapUnmanaged(u64, *Node) = .empty,
    occurrences: @import("occurrence.zig").Log = .{},
    lexical: lexical.Index = .{},
    vectors: vector_index.Index = .{},
    context: context_index.Index = .{},
    zone: zone_mod.PoolZone = .{},
    // Derived only. Deletion keeps bits; false positives cannot hide records.
    bloom: [1024]u64 = @splat(0),
    pub const create = createPool;
    pub const deinit = destroy;
    pub const matches = descriptorMatches;
    pub const reserve = implReserve;
    pub const replace = implReplace;
    pub const remove = implRemove;
    pub const evictHot = implEvictHot;
    pub const compactAfterDemote = implCompactAfterDemote;
    pub const maybe = implMaybe;
};

fn createPool(b: *Budget, id: []const u8, input: payload.Pool) !*Pool {
    try @import("../validation.zig").poolId(id);
    try input.validate();
    const a = b.allocator();
    const self = try a.create(Pool);
    errdefer a.destroy(self);
    const owned_id = try a.dupe(u8, id);
    errdefer a.free(owned_id);
    const space = input.vector_space orelse vectors.default_space;
    const space_id = try a.dupe(u8, space.id);
    self.* = .{
        .id = owned_id,
        .descriptor = .{
            .capacity = input.capacity,
            .vector_space = .{ .id = space_id, .dimensions = space.dimensions, .mode = space.mode },
        },
        .vectors = .{ .dim = @intCast(space.dimensions) },
    };
    return self;
}

fn destroy(self: *Pool, b: *Budget) void {
    const a = b.allocator();
    self.zone.deinit(b);
    self.context.deinit(b);
    self.vectors.deinit(b);
    self.lexical.deinit(b);
    self.occurrences.deinit(b);
    var nodes = self.records.valueIterator();
    while (nodes.next()) |node| node.*.release();
    self.records.deinit(a);
    self.contents.deinit(a);
    a.free(self.id);
    a.free(self.descriptor.vector_space.id);
    a.destroy(self);
}

fn descriptorMatches(self: *Pool, input: payload.Pool) bool {
    const space = input.vector_space orelse vectors.default_space;
    const own = self.descriptor.vector_space;
    return self.descriptor.capacity == input.capacity and space.mode == own.mode and
        space.dimensions == own.dimensions and std.mem.eql(u8, space.id, own.id);
}

fn implReserve(self: *Pool, b: *Budget, node: *Node) !void {
    const old = self.records.get(node.id);
    if (old == null and self.records.count() >= self.descriptor.capacity) return error.Capacity;
    try self.descriptor.vector_space.validateVector(node.record.memory.embedding);
    if (node.record.memory.context_embedding) |ctx| try self.context.validateVector(ctx);
    try self.records.ensureUnusedCapacity(b.allocator(), if (old == null) 1 else 0);
    try self.contents.ensureUnusedCapacity(b.allocator(), if (self.contents.contains(node.content_hash)) 0 else 1);
}

fn implReplace(self: *Pool, b: *Budget, node: *Node, lex: *lexical.PreparedDoc) void {
    const replaced = removeCore(self, b, node.id);
    self.records.putAssumeCapacity(node.id, node);
    node.next = self.contents.get(node.content_hash);
    self.contents.putAssumeCapacity(node.content_hash, node);
    self.bloom[node.content_hash % 65536 / 64] |= @as(u64, 1) << @as(u6, @intCast(node.content_hash % 64));
    self.lexical.applyDoc(b, lex);
    self.vectors.onPut(b, node, &self.records, replaced);
    self.context.onPut(b, node);
}

fn implRemove(self: *Pool, b: *Budget, id: u64) bool {
    if (!removeCore(self, b, id)) return false;
    self.vectors.onRemove(b, &self.records);
    self.context.onRemove(b, id);
    return true;
}

fn implEvictHot(self: *Pool, b: *Budget, id: u64) bool {
    if (!removeCore(self, b, id)) return false;
    if (self.vectors.graph != null) {
        self.vectors.dead_count += 1;
        self.vectors.live_indexed -|= 1;
    }
    self.context.onRemove(b, id);
    return true;
}

fn implCompactAfterDemote(self: *Pool, b: *Budget) void {
    self.vectors.compactAfterDemote(b, &self.records);
    self.context.compactAfterDemote(b);
}

fn removeCore(self: *Pool, b: *Budget, id: u64) bool {
    const removed = self.records.fetchRemove(id) orelse return false;
    const node = removed.value;
    self.lexical.remove(b, node);
    const head = self.contents.getPtr(node.content_hash).?;
    if (head.* == node) {
        if (node.next) |next| head.* = next else _ = self.contents.remove(node.content_hash);
    } else unlink(head.*, node);
    node.next = null;
    node.release();
    return true;
}

fn unlink(first: *Node, target: *Node) void {
    var previous = first;
    while (previous.next) |node| {
        if (node == target) {
            previous.next = node.next;
            return;
        }
        previous = node;
    }
    unreachable;
}

fn implMaybe(self: *Pool, hash: u64) bool {
    return self.bloom[hash % 65536 / 64] & (@as(u64, 1) << @as(u6, @intCast(hash % 64))) != 0;
}
