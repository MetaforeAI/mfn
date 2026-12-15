const std = @import("std");
const t = std.testing;
const io = @import("../storage/io.zig");
pub const Root = struct {
    temporary: t.TmpDir,
    path: []u8,
    pub const create = createRoot;
    pub fn deinit(self: *Root) void {
        t.allocator.free(self.path);
        self.temporary.cleanup();
    }
};

fn createRoot() !Root {
    var tmp = t.tmpDir(.{});
    errdefer tmp.cleanup();
    // Zig 0.16 opens Io.Dir with O_PATH; fchmod on that descriptor is EBADF.
    const fd = io.c.openat(tmp.dir.handle, ".", io.c.O_RDONLY | io.c.O_DIRECTORY | io.c.O_NOFOLLOW | io.c.O_CLOEXEC);
    if (fd < 0) return io.failure();
    defer _ = io.c.close(fd);
    if (io.c.fchmod(fd, 0o700) != 0) return io.failure();
    var cwd: [4097]u8 = undefined;
    if (io.c.getcwd(&cwd, cwd.len) == null) return io.failure();
    return .{ .temporary = tmp, .path = try std.fmt.allocPrint(t.allocator, "{s}/.zig-cache/tmp/{s}", .{ std.mem.sliceTo(&cwd, 0), tmp.sub_path }) };
}

pub fn id() ![36]u8 {
    var value = try @import("../storage/uuid.zig").random();
    std.mem.writeInt(u48, value[0..6], @intCast(@import("../../platform/time.zig").micros() / 1000), .big);
    value[6] = (value[6] & 15) | 0x70;
    return @import("../storage/uuid.zig").text(value);
}

pub fn request(operation: []const u8, pool: ?[]const u8, payload: anytype, operation_id: ?[]const u8, accepted: bool) ![]u8 {
    return @import("../protocol/output.zig").encode(t.allocator, .{ .version = @as(u8, 2), .request_id = "test", .operation = operation, .pool_id = pool, .payload = payload, .operation_id = operation_id, .durability = if (operation_id != null) (if (accepted) @as(?[]const u8, "accepted") else "committed") else null }, 10 * 1024 * 1024);
}

pub fn call(owner: *@import("engine.zig").Engine, body: []const u8) !std.json.Parsed(std.json.Value) {
    const reply = try owner.execute(t.allocator, body, @import("../../platform/time.zig").nanoTimestamp());
    defer t.allocator.free(reply.bytes);
    return @import("../protocol/json.zig").parse(t.allocator, reply.bytes);
}

pub fn committed(owner: *@import("engine.zig").Engine, body: []const u8) !void {
    const reply = try call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("committed", reply.value.object.get("status").?.string);
}

pub fn stop(owner: *@import("engine.zig").Engine) void {
    owner.shutdown(@import("../../platform/time.zig").nanoTimestamp() + 5 * std.time.ns_per_s) catch @panic("owning test failed to shut down cleanly");
    owner.destroy() catch @panic("owning test failed to release resources");
}

pub fn manual(owner: *@import("engine.zig").Engine) void {
    owner.scheduler_stop.store(true, .release);
    if (owner.scheduler) |thread| thread.join();
    owner.scheduler = null;
}
/// Explicit 384-D caller fixture: preserve the storage/queue workload without deriving text vectors.
pub const storage_space: @import("../vectors.zig").Space = .{ .id = "storage-fixture", .dimensions = 384, .mode = .caller };
pub const storage_embedding: @import("../record.zig").Embedding = .{ .space_id = storage_space.id, .values = &([_]f32{1} ++ [_]f32{0} ** 383) };
pub fn fixture(owner: *@import("engine.zig").Engine, content: []const u8, retention: @import("../protocol/payload.zig").Retention) !void {
    const create = try request("pool.put", "a", .{ .vector_space = storage_space, .capacity = @as(usize, 2) }, &try id(), false);
    defer t.allocator.free(create);
    const put = try request("memory.put", "a", .{ .memory_id = "1", .embedding = storage_embedding, .content = content, .retention = retention }, &try id(), false);
    defer t.allocator.free(put);
    try committed(owner, create);
    try committed(owner, put);
}

pub fn replace(owner: *@import("engine.zig").Engine, content: []const u8, retention: @import("../protocol/payload.zig").Retention) !void {
    const del = try request("memory.delete", "a", .{ .memory_id = "1" }, &try id(), false);
    defer t.allocator.free(del);
    try committed(owner, del);
    const put = try request("memory.put", "a", .{ .memory_id = "1", .embedding = storage_embedding, .content = content, .retention = retention }, &try id(), false);
    defer t.allocator.free(put);
    try committed(owner, put);
}

pub const Owned = struct {
    value: ?*@import("engine.zig").Engine,
    pub fn open(path: []const u8) !Owned {
        return .{ .value = try @import("engine.zig").Engine.open(t.allocator, path) };
    }
    pub fn close(self: *Owned) void {
        if (self.value) |owner| stop(owner);
        self.value = null;
    }
};

/// Pool "a" whose `dimensions`-wide vectors the caller gives (space "caller").
pub fn callerPool(owner: *@import("engine.zig").Engine, dimensions: usize) !void {
    const create = try request("pool.put", "a", .{ .capacity = @as(usize, 64), .vector_space = .{ .id = "caller", .dimensions = dimensions, .mode = "caller" } }, &try id(), false);
    defer t.allocator.free(create);
    try committed(owner, create);
}

/// A committed put of memory `memory_id` in pool "a" with the caller's vector.
pub fn putVector(owner: *@import("engine.zig").Engine, memory_id: []const u8, content: []const u8, values: []const f32) !void {
    const put = try request("memory.put", "a", .{ .memory_id = memory_id, .content = content, .embedding = .{ .space_id = "caller", .values = values } }, &try id(), false);
    defer t.allocator.free(put);
    try committed(owner, put);
}

pub const get = @import("../store/test_support.zig").get;

/// A guard for the fixture at a claimed expiry, copied from the retained record.
pub fn expiryGuard(owner: *@import("engine.zig").Engine, a: std.mem.Allocator, expires: u64, deadline: i128) !@import("../lifecycle.zig").ExpiryCandidate {
    const view = try get(owner.registry, "a", 1, deadline) orelse return error.MemoryNotFound;
    defer view.deinit();
    const seed = try @import("../telemetry/model.zig").seed("a", view.snapshot());
    const guard: @import("expiry_candidates.zig").Value = .{ .key = seed.key, .expires_at_us = expires };
    return guard.wire(a);
}

/// Every field of memory `memory_id` in pool "a" as JSON, or null when absent; caller frees.
pub fn recordBytes(registry: *@import("../store/state.zig").Registry, memory_id: u64) !?[]u8 {
    const held = try get(registry, "a", memory_id, @import("../../platform/time.zig").nanoTimestamp() + std.time.ns_per_s) orelse return null;
    defer held.deinit();
    return try held.encode(t.allocator);
}

/// The layer 1 directory of an engine root; caller frees.
pub fn layerPath(root: *const Root) ![]u8 {
    return std.fmt.allocPrint(t.allocator, "{s}/layer1", .{root.path});
}

/// The bytes of a file in `layer`; caller frees.
pub fn readFile(layer: []const u8, name: []const u8) ![]u8 {
    const dir = try io.Dir.open(layer);
    defer dir.close();
    const fd = try dir.file(name, false);
    defer _ = io.c.close(fd);
    return io.readAll(t.allocator, fd, 1 << 30);
}

/// Replaces a file in `layer` with `bytes`.
pub fn writeFile(layer: []const u8, name: []const u8, bytes: []const u8) !void {
    const dir = try io.Dir.open(layer);
    defer dir.close();
    const fd = try dir.file(name, false);
    defer _ = io.c.close(fd);
    if (io.c.ftruncate(fd, 0) != 0) return io.failure();
    try io.writeAll(fd, bytes);
}

/// How many times `needle` occurs in plain bytes across the files of `layer`.
pub fn occurrences(layer: []const u8, needle: []const u8) !usize {
    const directory = @import("../storage/directory.zig");
    const dir = try io.Dir.open(layer);
    defer dir.close();
    const names = try directory.names(t.allocator, dir, 64);
    defer t.allocator.free(names);
    defer directory.freeNames(t.allocator, names);
    var total: usize = 0;
    for (names) |name| {
        if (std.mem.eql(u8, name, "pins")) continue;
        const bytes = try readFile(layer, name);
        defer t.allocator.free(bytes);
        total += std.mem.count(u8, bytes, needle);
    }
    return total;
}

/// Each journal frame's offset, end and stored body parts, in order.
pub const Frame = struct { start: usize, end: usize, json: []const u8, attachment: []const u8 };

pub fn frames(bytes: []const u8) ![]Frame {
    var list: std.ArrayList(Frame) = .empty;
    errdefer list.deinit(t.allocator);
    var offset: usize = 24;
    while (offset + 12 <= bytes.len) {
        const end = offset + 12 + std.mem.readInt(u32, bytes[offset..][0..4], .little);
        if (end > bytes.len) break;
        const parts = try @import("../storage/body.zig").split(bytes[offset + 12 .. end]);
        try list.append(t.allocator, .{ .start = offset, .end = end, .json = parts.json, .attachment = parts.attachment });
        offset = end;
    }
    return list.toOwnedSlice(t.allocator);
}

/// A journal frame around `body_bytes` with its length, complement and CRC-32.
pub fn frame(a: std.mem.Allocator, body_bytes: []const u8) ![]u8 {
    const bytes = try a.alloc(u8, body_bytes.len + 12);
    const length: u32 = @intCast(body_bytes.len);
    std.mem.writeInt(u32, bytes[0..4], length, .little);
    std.mem.writeInt(u32, bytes[4..8], ~length, .little);
    std.mem.writeInt(u32, bytes[8..12], std.hash.Crc32.hash(body_bytes), .little);
    @memcpy(bytes[12..], body_bytes);
    return bytes;
}
