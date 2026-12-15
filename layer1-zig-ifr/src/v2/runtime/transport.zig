//! Nonblocking bounded writes/reads. One caller-provided first-byte deadline.
const std = @import("std");
const c = @import("../storage/io.zig").c;
const time = @import("../../platform/time.zig");

pub fn wait(fd: c_int, event: c_short, deadline: i128) !void {
    while (true) {
        try time.check(deadline);
        var poll: c.struct_pollfd = .{ .fd = fd, .events = event, .revents = 0 };
        const ready = c.poll(&poll, 1, 5);
        if (ready > 0) return;
        if (ready < 0 and c.__errno_location().* != c.EINTR) return error.PeerClosed;
    }
}

pub fn send(fd: c_int, bytes: []const u8, deadline: i128) !void {
    var offset: usize = 0;
    while (offset < bytes.len) {
        try time.check(deadline);
        const count = c.send(fd, bytes[offset..].ptr, bytes.len - offset, c.MSG_NOSIGNAL);
        if (count < 0) {
            if (try retry(fd, c.POLLOUT, deadline)) continue;
            return error.PeerClosed;
        }
        if (count == 0) return error.PeerClosed;
        offset += @intCast(count);
    }
}

pub fn receive(fd: c_int, bytes: []u8, deadline: i128) !void {
    var offset: usize = 0;
    while (offset < bytes.len) {
        try time.check(deadline);
        const count = c.recv(fd, bytes[offset..].ptr, bytes.len - offset, 0);
        if (count < 0) {
            if (try retry(fd, c.POLLIN, deadline)) continue;
            return error.PeerClosed;
        }
        if (count == 0) return error.PeerClosed;
        offset += @intCast(count);
    }
}

fn retry(fd: c_int, event: c_short, deadline: i128) !bool {
    if (c.__errno_location().* == c.EINTR) return true;
    if (c.__errno_location().* != c.EAGAIN) return false;
    try wait(fd, event, deadline);
    return true;
}
