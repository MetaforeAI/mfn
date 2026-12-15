//! Durable symlink-free 0600 disk storage for Warm canonical format-2 payloads.
const std = @import("std");
const io = @import("../storage/io.zig");
const directory = @import("../storage/directory.zig");
const body = @import("../storage/body.zig");
const uuid = @import("../storage/uuid.zig");
const json = @import("../protocol/json.zig");
const stored = @import("../owner/stored.zig");
const record = @import("../record.zig");

pub const EncodedBody = struct {
    bytes: []u8,
    sha256: [32]u8,
};

pub fn encodeCanonicalBody(a: std.mem.Allocator, pool_id: []const u8, rec: record.Canonical) !EncodedBody {
    const parts = try stored.encode(a, pool_id, rec);
    defer parts.deinit(a);
    const bytes = try body.encode(a, .{ .json = parts.json, .attachment = parts.attachment });
    errdefer a.free(bytes);
    var sha: [32]u8 = undefined;
    std.crypto.hash.sha2.Sha256.hash(bytes, &sha, .{});
    return .{ .bytes = bytes, .sha256 = sha };
}

pub fn warmFileName(buf: *[32]u8, id: u64) ![]const u8 {
    return std.fmt.bufPrint(buf, "{d}.v2", .{id});
}

pub fn openExistingChild(parent: io.Dir, name: []const u8) !?io.Dir {
    var buf: [129]u8 = undefined;
    const zname = try io.nameZ(&buf, name);
    const fd = io.c.openat(parent.fd, zname.ptr, io.c.O_RDONLY | io.c.O_DIRECTORY | io.c.O_CLOEXEC | io.c.O_NOFOLLOW);
    if (fd < 0) {
        if (io.c.__errno_location().* == io.c.ENOENT) return null;
        return io.failure();
    }
    errdefer _ = io.c.close(fd);
    const info = try io.stat(fd);
    if (info.st_uid != io.c.geteuid() or info.st_mode & 0o077 != 0) return error.UnsafePermissions;
    return .{ .fd = fd };
}

pub fn atomicWriteRaw(dir: io.Dir, name: []const u8, bytes: []const u8) !void {
    var tmp_buf: [64]u8 = undefined;
    const tmp_id = uuid.text(try uuid.random());
    const tmp_name = try std.fmt.bufPrint(&tmp_buf, "pending-{s}", .{tmp_id});
    const fd = try dir.file(tmp_name, true);
    defer _ = io.c.close(fd);
    errdefer @import("../storage/candidate.zig").remove(dir, tmp_name);
    try io.writeAll(fd, bytes);
    try io.syncFd(fd);
    var from_buf: [129]u8 = undefined;
    var to_buf: [129]u8 = undefined;
    const from = try io.nameZ(&from_buf, tmp_name);
    const to = try io.nameZ(&to_buf, name);
    if (io.c.renameat(dir.fd, from.ptr, dir.fd, to.ptr) != 0) return io.failure();
    try dir.sync();
}

pub fn writeWarmFile(data_dir: io.Dir, pool_id: []const u8, id: u64, bytes: []const u8) !void {
    const warm_dir = try data_dir.child("warm");
    defer warm_dir.close();
    const pool_dir = try warm_dir.child(pool_id);
    defer pool_dir.close();
    var name_buf: [32]u8 = undefined;
    const name = try warmFileName(&name_buf, id);
    try atomicWriteRaw(pool_dir, name, bytes);
}

pub fn readWarmBytes(a: std.mem.Allocator, data_dir: io.Dir, pool_id: []const u8, id: u64, expected_sha: [32]u8) ![]u8 {
    const warm_dir = (try openExistingChild(data_dir, "warm")) orelse return error.NotFound;
    defer warm_dir.close();
    const pool_dir = (try openExistingChild(warm_dir, pool_id)) orelse return error.NotFound;
    defer pool_dir.close();
    var name_buf: [32]u8 = undefined;
    const name = try warmFileName(&name_buf, id);
    const fd = try pool_dir.file(name, false);
    defer _ = io.c.close(fd);
    const bytes = try io.readAll(a, fd, body.max_bytes);
    errdefer a.free(bytes);
    var actual: [32]u8 = undefined;
    std.crypto.hash.sha2.Sha256.hash(bytes, &actual, .{});
    if (!std.mem.eql(u8, &actual, &expected_sha)) return error.CorruptStorage;
    return bytes;
}

pub fn loadWarmRecord(arena: std.mem.Allocator, data_dir: io.Dir, pool_id: []const u8, id: u64, expected_sha: [32]u8) !record.Canonical {
    const bytes = try readWarmBytes(arena, data_dir, pool_id, id, expected_sha);
    const parts = try body.split(bytes);
    const parsed = try json.parse(arena, parts.json);
    const put = try stored.decode(parsed.arena.allocator(), parsed.value, parts.attachment);
    if (!std.mem.eql(u8, put.pool_id, pool_id)) return error.CorruptStorage;
    if ((try record.positive(put.record.memory.memory_id)) != id) return error.CorruptStorage;
    return put.record;
}

pub fn hasVerifiedWarmFile(a: std.mem.Allocator, data_dir: io.Dir, pool_id: []const u8, id: u64, expected_sha: [32]u8) bool {
    const bytes = readWarmBytes(a, data_dir, pool_id, id, expected_sha) catch return false;
    a.free(bytes);
    return true;
}

pub fn ensureWarmFile(a: std.mem.Allocator, data_dir: io.Dir, pool_id: []const u8, rec: record.Canonical, expected_sha: [32]u8) !void {
    const id = try record.positive(rec.memory.memory_id);
    if (hasVerifiedWarmFile(a, data_dir, pool_id, id, expected_sha)) return;
    const encoded = try encodeCanonicalBody(a, pool_id, rec);
    defer a.free(encoded.bytes);
    if (!std.mem.eql(u8, &encoded.sha256, &expected_sha)) return error.CorruptStorage;
    try writeWarmFile(data_dir, pool_id, id, encoded.bytes);
}

pub fn removeWarmFile(data_dir: io.Dir, pool_id: []const u8, id: u64) void {
    const warm_dir = (openExistingChild(data_dir, "warm") catch return) orelse return;
    defer warm_dir.close();
    const pool_dir = (openExistingChild(warm_dir, pool_id) catch return) orelse return;
    defer pool_dir.close();
    var name_buf: [32]u8 = undefined;
    const name = warmFileName(&name_buf, id) catch return;
    directory.remove(pool_dir, name) catch {};
}
