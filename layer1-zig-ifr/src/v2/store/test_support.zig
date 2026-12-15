const std = @import("std");
const model = @import("../record.zig");
const Registry = @import("state.zig").Registry;
pub const space = @import("../vectors.zig").Space{ .id = "fixture", .dimensions = 2, .mode = .caller };

pub fn deadline() i128 {
    return @import("../../platform/time.zig").nanoTimestamp() + 5 * std.time.ns_per_s;
}

pub fn get(self: *Registry, pool_id: []const u8, id: u64, deadline_ns: i128) !?@import("node.zig").View {
    try @import("../validation.zig").poolId(pool_id);
    if (id == 0) return error.InvalidMemory;
    try self.mutex.lockUntil(deadline_ns);
    defer self.mutex.unlock();
    self.gets +|= 1;
    const pool = self.pools.get(pool_id) orelse return error.PoolNotFound;
    const node = pool.records.get(id) orelse return null;
    node.retain();
    _ = node.budget.held_views.fetchAdd(1, .monotonic);
    self.matches +|= 1;
    return .{ .handle = node };
}

pub fn createPool(registry: *Registry, id: []const u8, capacity: usize) !void {
    var tx = try registry.begin(deadline());
    defer tx.deinit();
    try tx.preparePool(id, .{ .vector_space = space, .capacity = capacity });
    tx.apply();
}

pub fn put(registry: *Registry, a: std.mem.Allocator, pool: []const u8, id: u64, content: []const u8, sequence: u64) !void {
    const body = try canonical(a, id, content, sequence);
    defer a.free(body);
    var tx = try registry.begin(deadline());
    defer tx.deinit();
    try tx.preparePut(pool, body);
    tx.apply();
}

pub fn remove(registry: *Registry, pool: []const u8, id: u64) !void {
    var tx = try registry.begin(deadline());
    defer tx.deinit();
    try tx.prepareDelete(pool, id);
    tx.apply();
}

pub fn canonical(a: std.mem.Allocator, id: u64, content: []const u8, sequence: u64) ![]u8 {
    return canonicalWith(a, id, content, sequence, "fixture", &.{ 0.6, 0.8 });
}

pub fn createPoolSpace(registry: *Registry, id: []const u8, capacity: usize, vector_space: @import("../vectors.zig").Space) !void {
    var tx = try registry.begin(deadline());
    defer tx.deinit();
    try tx.preparePool(id, .{ .vector_space = vector_space, .capacity = capacity });
    tx.apply();
}

pub fn canonicalWith(a: std.mem.Allocator, id: u64, content: []const u8, sequence: u64, space_id: []const u8, values: []const f32) ![]u8 {
    return canonicalRetained(a, id, content, sequence, space_id, values, .{ .pinned = false, .expires_at_us = null });
}

pub fn canonicalRetained(a: std.mem.Allocator, id: u64, content: []const u8, sequence: u64, space_id: []const u8, values: []const f32, retention: model.Retention) ![]u8 {
    return canonicalShaped(a, id, content, sequence, space_id, values, .{ .retention = retention });
}

/// What a fixture record may vary beyond its id, content and vector.
pub const Shape = struct { retention: model.Retention = .{ .pinned = false, .expires_at_us = null }, created_at_us: u64 = 123, occurred_at_us: ?u64 = null, tags: []const []const u8 = &.{"kept"} };

pub fn canonicalShaped(a: std.mem.Allocator, id: u64, content: []const u8, sequence: u64, space_id: []const u8, values: []const f32, shape: Shape) ![]u8 {
    var id_buffer: [20]u8 = undefined;
    var revision_buffer: [20]u8 = undefined;
    var operation_buffer: [36]u8 = undefined;
    const origin: model.ReceiptIdentity = .{
        .store_generation = "00000000-0000-4000-8000-000000000001",
        .writer_epoch = "00000000-0000-4000-8000-000000000002",
        .sequence = sequence,
        .operation_id = try std.fmt.bufPrint(&operation_buffer, "0199dab0-0000-7000-8000-{x:0>12}", .{sequence}),
    };
    const record: model.Canonical = .{
        .format_version = 1,
        .content_revision = try std.fmt.bufPrint(&revision_buffer, "{d}", .{sequence}),
        .provenance = .{ .layer = 1, .receipt = origin },
        .memory = .{
            .memory_id = try std.fmt.bufPrint(&id_buffer, "{d}", .{id}),
            .content = content,
            .embedding = .{ .space_id = space_id, .values = values },
            .tags = shape.tags,
            .metadata = .{},
            .retention = shape.retention,
        },
        .created_at_us = shape.created_at_us,
        .occurred_at_us = shape.occurred_at_us orelse shape.created_at_us,
        .last_accessed_at_us = shape.created_at_us,
        .access_count = 0,
        .attention = .{ .activation = 1, .updated_at_us = shape.created_at_us, .half_life_us = 604_800_000_000 },
        .telemetry_receipt = origin,
    };
    return @import("../protocol/output.zig").encode(a, record, @import("../protocol/json.zig").max_bytes);
}
