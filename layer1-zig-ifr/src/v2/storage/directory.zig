const std = @import("std");
const io = @import("io.zig");
const c = io.c;

pub fn names(a: std.mem.Allocator, dir: io.Dir, maximum: usize) ![][]u8 {
    const fd = c.openat(dir.fd, ".", c.O_RDONLY | c.O_DIRECTORY | c.O_CLOEXEC | c.O_NOFOLLOW);
    if (fd < 0) return io.failure();
    const stream = c.fdopendir(fd) orelse {
        _ = c.close(fd);
        return io.failure();
    };
    defer _ = c.closedir(stream);
    var list: std.ArrayList([]u8) = .empty;
    errdefer freeNames(a, list.items);
    defer list.deinit(a);
    while (true) {
        c.__errno_location().* = 0;
        const entry = c.readdir(stream) orelse break;
        const name = std.mem.sliceTo(@as([*:0]const u8, @ptrCast(&entry.*.d_name)), 0);
        if (std.mem.eql(u8, name, ".") or std.mem.eql(u8, name, "..")) continue;
        if (list.items.len >= maximum) return error.Capacity;
        const owned = try a.dupe(u8, name);
        errdefer a.free(owned);
        try list.append(a, owned);
    }
    if (c.__errno_location().* != 0) return io.failure();
    return list.toOwnedSlice(a);
}

pub fn freeNames(a: std.mem.Allocator, list: [][]u8) void {
    for (list) |name| a.free(name);
}

pub fn atomicWrite(a: std.mem.Allocator, dir: io.Dir, name: []const u8, bytes: []const u8) !void {
    try @import("../protocol/json.zig").preflight(a, bytes);
    var temporary_buffer: [64]u8 = undefined;
    const id = @import("uuid.zig").text(try @import("uuid.zig").random());
    const temporary = try std.fmt.bufPrint(&temporary_buffer, "pending-{s}", .{id});
    const fd = try dir.file(temporary, true);
    defer _ = c.close(fd);
    errdefer @import("candidate.zig").remove(dir, temporary); // A renamed publication is not touched.
    try io.writeAll(fd, bytes);
    try io.syncFd(fd);
    var from_buffer: [129]u8 = undefined;
    var to_buffer: [129]u8 = undefined;
    const from = try io.nameZ(&from_buffer, temporary);
    const to = try io.nameZ(&to_buffer, name);
    if (c.renameat(dir.fd, from.ptr, dir.fd, to.ptr) != 0) return io.failure();
    try dir.sync(); // Publication uncertainty is a fatal writer condition.
}

pub fn remove(dir: io.Dir, name: []const u8) !void {
    const fd = try dir.file(name, false);
    defer _ = c.close(fd);
    var buffer: [129]u8 = undefined;
    const path = try io.nameZ(&buffer, name);
    if (c.unlinkat(dir.fd, path.ptr, 0) != 0) return io.failure();
    try dir.sync();
}
