//! Descriptor-relative Linux operations. Never follow a service-path symlink.
const std = @import("std");
pub const c = @import("../../platform/c.zig").c;
pub const Dir = struct {
    fd: c_int,
    pub const open = openDirectory;
    pub const close = closeDirectory;
    pub const file = openFile;
    pub const exists = implExists;
    pub const plain = implPlain;
    pub const sync = syncDirectory;
    pub const child = childDirectory;
};

pub fn failure() anyerror {
    return switch (c.__errno_location().*) {
        c.ENOENT => error.NotFound,
        c.EEXIST => error.AlreadyExists,
        c.ENOSPC, c.EDQUOT, c.EFBIG => error.NoSpace,
        c.EACCES, c.EPERM => error.PermissionDenied,
        c.EWOULDBLOCK => error.Locked,
        c.ELOOP, c.ENOTDIR => error.UnsafePath,
        else => error.StorageIo,
    };
}

pub fn nameZ(buffer: []u8, name: []const u8) ![:0]u8 {
    try safeName(name);
    if (name.len >= buffer.len) return error.UnsafePath;
    @memcpy(buffer[0..name.len], name);
    buffer[name.len] = 0;
    return buffer[0..name.len :0];
}

pub fn safeName(name: []const u8) !void {
    if (name.len == 0 or name.len > 128 or std.mem.indexOf(u8, name, "..") != null) return error.UnsafePath;
    for (name) |byte| if (!std.ascii.isAlphanumeric(byte) and std.mem.indexOfScalar(u8, "-._", byte) == null) return error.UnsafePath;
}

fn openDirectory(path: []const u8) !Dir {
    if (path.len == 0 or path[0] != '/' or path.len > 4096 or std.mem.indexOfScalar(u8, path, 0) != null) return error.UnsafePath;
    var fd = c.open("/", c.O_RDONLY | c.O_DIRECTORY | c.O_CLOEXEC);
    if (fd < 0) return failure();
    errdefer _ = c.close(fd);
    var parts = std.mem.tokenizeScalar(u8, path, '/');
    while (parts.next()) |part| {
        if (std.mem.eql(u8, part, ".") or std.mem.eql(u8, part, "..")) return error.UnsafePath;
        var buffer: [256]u8 = undefined;
        if (part.len >= buffer.len) return error.UnsafePath;
        @memcpy(buffer[0..part.len], part);
        buffer[part.len] = 0;
        const name = buffer[0..part.len :0];
        const next = try descend(fd, name);
        _ = c.close(fd);
        fd = next;
    }
    const info = try stat(fd);
    if (info.st_uid != c.geteuid() or info.st_mode & 0o077 != 0) return error.UnsafePermissions;
    return .{ .fd = fd };
}

fn descend(parent: c_int, name: [:0]const u8) !c_int {
    var fd = c.openat(parent, name.ptr, c.O_RDONLY | c.O_DIRECTORY | c.O_CLOEXEC | c.O_NOFOLLOW);
    if (fd < 0 and c.__errno_location().* == c.ENOENT) {
        if (c.mkdirat(parent, name.ptr, 0o700) != 0) return failure();
        try syncFd(parent);
        fd = c.openat(parent, name.ptr, c.O_RDONLY | c.O_DIRECTORY | c.O_CLOEXEC | c.O_NOFOLLOW);
    }
    if (fd < 0) return failure();
    errdefer _ = c.close(fd);
    const info = try stat(fd);
    const trusted = info.st_uid == 0 or info.st_uid == c.geteuid();
    const sticky_root = info.st_uid == 0 and info.st_mode & 0o1000 != 0;
    if (!trusted or (info.st_mode & 0o022 != 0 and !sticky_root)) return error.UnsafePermissions;
    return fd;
}

fn closeDirectory(self: Dir) void {
    _ = c.close(self.fd);
}

fn childDirectory(self: Dir, name: []const u8) !Dir {
    var buffer: [129]u8 = undefined;
    const fd = try descend(self.fd, try nameZ(&buffer, name));
    errdefer _ = c.close(fd);
    const info = try stat(fd);
    if (info.st_uid != c.geteuid() or info.st_mode & 0o077 != 0) return error.UnsafePermissions;
    return .{ .fd = fd };
}

fn syncDirectory(self: Dir) !void {
    try syncFd(self.fd);
}

pub fn stat(fd: c_int) !c.struct_stat {
    var value: c.struct_stat = undefined;
    if (c.fstat(fd, &value) != 0) return failure();
    return value;
}

pub fn regular(fd: c_int) !void {
    if (!isPlain(try stat(fd))) return error.UnsafePermissions;
}

/// A regular file of this user, private, with one link: the only kind of file layer 1 writes.
fn isPlain(info: c.struct_stat) bool {
    return info.st_mode & c.S_IFMT == c.S_IFREG and info.st_uid == c.geteuid() and info.st_mode & 0o077 == 0 and info.st_nlink == 1;
}

fn openFile(self: Dir, name: []const u8, create: bool) !c_int {
    var buffer: [129]u8 = undefined;
    const path = try nameZ(&buffer, name);
    const fd = c.openat(self.fd, path.ptr, c.O_RDWR | c.O_NONBLOCK | c.O_CLOEXEC | c.O_NOFOLLOW | @as(c_int, if (create) c.O_CREAT | c.O_EXCL else 0), @as(c_uint, 0o600));
    if (fd < 0) return failure();
    errdefer _ = c.close(fd);
    try regular(fd);
    return fd;
}

/// Whether `name` is a plain file layer 1 could have written, read without following or
/// opening it; false when absent.
fn implPlain(self: Dir, name: []const u8) !bool {
    var buffer: [129]u8 = undefined;
    const path = try nameZ(&buffer, name);
    var info: c.struct_stat = undefined;
    if (c.fstatat(self.fd, path.ptr, &info, c.AT_SYMLINK_NOFOLLOW) == 0) return isPlain(info);
    if (c.__errno_location().* == c.ENOENT) return false;
    return failure();
}

fn implExists(self: Dir, name: []const u8) !bool {
    var buffer: [129]u8 = undefined;
    const path = try nameZ(&buffer, name);
    var info: c.struct_stat = undefined;
    if (c.fstatat(self.fd, path.ptr, &info, c.AT_SYMLINK_NOFOLLOW) == 0) return true;
    if (c.__errno_location().* == c.ENOENT) return false;
    return failure();
}

pub fn syncFd(fd: c_int) !void {
    while (c.fsync(fd) != 0) {
        if (c.__errno_location().* != c.EINTR) return failure();
    }
}

pub fn writeAll(fd: c_int, bytes: []const u8) !void {
    var offset: usize = 0;
    while (offset < bytes.len) {
        const count = c.write(fd, bytes[offset..].ptr, bytes.len - offset);
        if (count < 0) {
            if (c.__errno_location().* == c.EINTR) continue;
            return failure();
        }
        if (count == 0) return error.StorageIo;
        offset += @intCast(count);
    }
}

pub fn readAt(fd: c_int, bytes: []u8, position: u64) !usize {
    var offset: usize = 0;
    while (offset < bytes.len) {
        const count = c.pread(fd, bytes[offset..].ptr, bytes.len - offset, @as(c.off_t, @intCast(position + offset)));
        if (count < 0) {
            if (c.__errno_location().* == c.EINTR) continue;
            return failure();
        }
        if (count == 0) break;
        offset += @intCast(count);
    }
    return offset;
}

pub fn readAll(a: std.mem.Allocator, fd: c_int, limit: usize) ![]u8 {
    const info = try stat(fd);
    if (info.st_size < 0 or info.st_size > limit) return error.CorruptStorage;
    const bytes = try a.alloc(u8, @intCast(info.st_size));
    errdefer a.free(bytes);
    if (try readAt(fd, bytes, 0) != bytes.len) return error.CorruptStorage;
    return bytes;
}
