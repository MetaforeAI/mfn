const std = @import("std");
const io = @import("io.zig");
const uuid = @import("uuid.zig");
const m = @import("manifest.zig");
pub const magic = "MFNWAL2\n";

pub fn header(fd: c_int, generation: uuid.Uuid) !void {
    try io.writeAll(fd, magic);
    try io.writeAll(fd, &generation);
    try io.syncFd(fd);
}

pub fn verifyHeader(fd: c_int, generation: uuid.Uuid) !void {
    var bytes: [24]u8 = undefined;
    if (try io.readAt(fd, &bytes, 0) != bytes.len or !std.mem.eql(u8, bytes[0..8], magic) or !std.mem.eql(u8, bytes[8..], &generation)) return error.UnsupportedStorage;
}

pub const Digest = struct { bytes: u64, sha256: [32]u8 };
/// Set when the owner closes; a hash stops between two 64 KiB reads with `error.Closed`.
pub const Cancel = ?*const std.atomic.Value(bool);

pub fn descriptor(dir: io.Dir, name: []const u8) !m.File {
    return descriptorUnless(dir, name, null);
}

pub fn descriptorUnless(dir: io.Dir, name: []const u8, cancel: Cancel) !m.File {
    const fd = try dir.file(name, false);
    defer _ = io.c.close(fd);
    const result = try digestUnless(fd, cancel);
    return .{ .path = name, .bytes = result.bytes, .sha256 = result.sha256 };
}

pub fn digestUnless(fd: c_int, cancel: Cancel) !Digest {
    var sha = std.crypto.hash.sha2.Sha256.init(.{});
    var buffer: [64 * 1024]u8 = undefined;
    var position: u64 = 0;
    while (true) {
        if (cancel) |flag| if (flag.load(.acquire)) return error.Closed;
        const count = try io.readAt(fd, &buffer, position);
        if (count == 0) break;
        sha.update(buffer[0..count]);
        position += count;
    }
    return .{ .bytes = position, .sha256 = sha.finalResult() };
}

pub fn verify(fd: c_int, file: m.File) !void {
    return verifyUnless(fd, file, null);
}

pub fn verifyUnless(fd: c_int, file: m.File, cancel: Cancel) !void {
    const actual = try digestUnless(fd, cancel);
    if (actual.bytes != file.bytes or !std.mem.eql(u8, &actual.sha256, &file.sha256)) return error.CorruptStorage;
}

pub fn loadRoot(a: std.mem.Allocator, dir: io.Dir) !m.Root {
    const fd = try dir.file("manifest.v2.json", false);
    defer _ = io.c.close(fd);
    const bytes = try io.readAll(a, fd, 1024 * 1024);
    defer a.free(bytes);
    return m.Root.parse(a, bytes);
}

pub fn publish(a: std.mem.Allocator, dir: io.Dir, root: m.Root) !void {
    const bytes = try @import("../protocol/output.zig").encode(a, root.value, 1024 * 1024);
    defer a.free(bytes);
    try @import("directory.zig").atomicWrite(a, dir, "manifest.v2.json", bytes);
}

pub fn lock(dir: io.Dir, name: []const u8) !c_int {
    const fd = dir.file(name, !try dir.exists(name)) catch |err| {
        if (err != error.AlreadyExists) return err;
        return lock(dir, name); // Another owner created it between the two calls.
    };
    errdefer _ = io.c.close(fd);
    if (io.c.flock(fd, io.c.LOCK_EX | io.c.LOCK_NB) != 0) return io.failure();
    return fd;
}

/// `lock`, retried every 20 ms while another holder has it, until `until` (then
/// `error.Locked`) or until `cancel` is set (then `error.Closed`).
pub fn lockUntil(dir: io.Dir, name: []const u8, until: i128, cancel: Cancel) !c_int {
    const time = @import("../../platform/time.zig");
    while (true) {
        if (cancel) |flag| if (flag.load(.acquire)) return error.Closed;
        if (lock(dir, name)) |fd| return fd else |err| {
            if (err != error.Locked or time.nanoTimestamp() + 20 * std.time.ns_per_ms >= until) return err;
        }
        time.sleep(20 * std.time.ns_per_ms);
    }
}
