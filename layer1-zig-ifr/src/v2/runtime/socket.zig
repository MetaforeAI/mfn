//! UID-private socket lease with conservative stale-inode reclamation.
const std = @import("std");
const io = @import("../storage/io.zig");
const c = io.c;
pub const Socket = struct {
    dir: io.Dir,
    lock_fd: c_int,
    fd: c_int,
    inode: c.ino_t,
    pub const open = openSocket;
    pub const close = closeSocket;
};
pub fn openSocket(root: []const u8) !Socket {
    const dir = try io.Dir.open(root);
    errdefer dir.close();
    const owner_lock = try @import("../storage/files.zig").lock(dir, "layer1.sock.lock");
    errdefer _ = c.close(owner_lock);
    var address: c.struct_sockaddr_un = std.mem.zeroes(c.struct_sockaddr_un);
    address.sun_family = c.AF_UNIX;
    _ = try std.fmt.bufPrintZ(&address.sun_path, "{s}/layer1.sock", .{std.mem.trimEnd(u8, root, "/")});
    try reclaim(dir, &address);
    const fd = c.socket(c.AF_UNIX, c.SOCK_STREAM | c.SOCK_NONBLOCK | c.SOCK_CLOEXEC, 0);
    if (fd < 0) return io.failure();
    errdefer _ = c.close(fd);
    if (c.bind(fd, .{ .__sockaddr_un__ = &address }, @sizeOf(c.struct_sockaddr_un)) != 0) return io.failure();
    const inode = try inodeAt(dir);
    errdefer unlinkOwned(dir, inode) catch {};
    if (c.fchmodat(dir.fd, "layer1.sock", 0o600, 0) != 0 or c.listen(fd, 16) != 0) return io.failure();
    return .{ .dir = dir, .lock_fd = owner_lock, .fd = fd, .inode = inode };
}

fn inodeAt(dir: io.Dir) !c.ino_t {
    var info: c.struct_stat = undefined;
    if (c.fstatat(dir.fd, "layer1.sock", &info, c.AT_SYMLINK_NOFOLLOW) != 0) return io.failure();
    if (info.st_mode & c.S_IFMT != c.S_IFSOCK or info.st_uid != c.geteuid()) return error.UnsafePath;
    return info.st_ino;
}

fn reclaim(dir: io.Dir, address: *const c.struct_sockaddr_un) !void {
    if (!try dir.exists("layer1.sock")) return;
    const inode = try inodeAt(dir);
    const probe = c.socket(c.AF_UNIX, c.SOCK_STREAM | c.SOCK_NONBLOCK | c.SOCK_CLOEXEC, 0);
    if (probe < 0) return io.failure();
    defer _ = c.close(probe);
    if (c.connect(probe, .{ .__sockaddr_un__ = address }, @sizeOf(c.struct_sockaddr_un)) == 0) return error.LiveSocket;
    if (c.__errno_location().* != c.ECONNREFUSED) return error.LiveSocket;
    try unlinkOwned(dir, inode);
}

fn unlinkOwned(dir: io.Dir, inode: c.ino_t) !void {
    if (!try dir.exists("layer1.sock")) return;
    if (try inodeAt(dir) != inode) return error.SocketReplaced;
    if (c.unlinkat(dir.fd, "layer1.sock", 0) != 0) return io.failure();
}

fn closeSocket(self: Socket) !void {
    _ = c.close(self.fd);
    defer _ = c.close(self.lock_fd);
    defer self.dir.close();
    try unlinkOwned(self.dir, self.inode);
}
