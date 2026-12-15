//! Garbage collection of retired files that no lease protects. The files of one pass are
//! opened and listed under the journal lock, hashed with it released (a retired file is
//! never written again, and the open descriptor pins its inode), then removed and dropped
//! from the manifest under the lock again. Never removes a file the manifest does not list.
const std = @import("std");
const j = @import("journal.zig");
const io = @import("io.zig");
const m = @import("manifest.zig");
const pins = @import("pins.zig");
const time = @import("../../platform/time.zig");

/// A retired file this pass may remove: its descriptor (the path owned) and an open descriptor.
const Doomed = struct { file: m.File, fd: c_int };

const Pass = struct {
    allocator: std.mem.Allocator,
    items: std.ArrayList(Doomed) = .empty,

    fn deinit(self: *Pass) void {
        for (self.items.items) |item| {
            _ = io.c.close(item.fd);
            self.allocator.free(item.file.path);
        }
        self.items.deinit(self.allocator);
    }

    fn verified(self: *const Pass, file: m.File) bool {
        for (self.items.items) |item| {
            if (std.mem.eql(u8, item.file.path, file.path) and item.file.bytes == file.bytes and std.mem.eql(u8, &item.file.sha256, &file.sha256)) return true;
        }
        return false;
    }
};

pub fn collect(self: *j.Journal, deadline: i128) !void {
    var pass: Pass = .{ .allocator = self.allocator };
    defer pass.deinit();
    try gather(self, &pass, deadline);
    for (pass.items.items) |item| {
        try time.check(deadline);
        try @import("files.zig").verify(item.fd, item.file);
    }
    try sweep(self, &pass, deadline);
}

/// Under the journal lock: opens each retired file that exists and no lease protects.
fn gather(self: *j.Journal, pass: *Pass, deadline: i128) !void {
    try self.disk_mutex.lockUntil(deadline);
    defer self.disk_mutex.unlock();
    try j.healthy(self);
    const dir = try self.disk.dir.child("pins");
    defer dir.close();
    var leases = try pins.list(self.allocator, dir);
    defer leases.deinit(self.allocator);
    defer for (leases.items) |lease| lease.deinit();
    for (self.disk.root.value.body.retired_files) |file| {
        if (pins.protected(leases.items, file.path)) continue;
        if (!try self.disk.dir.exists(file.path)) continue;
        const fd = try self.disk.dir.file(file.path, false);
        errdefer _ = io.c.close(fd);
        const path = try self.allocator.dupe(u8, file.path);
        errdefer self.allocator.free(path);
        try pass.items.append(self.allocator, .{ .file = .{ .path = path, .bytes = file.bytes, .sha256 = file.sha256 }, .fd = fd });
    }
}

/// Under the journal lock again: removes the verified files still listed and unprotected,
/// drops files already gone, keeps everything else (a file retired meanwhile waits for the next pass).
fn sweep(self: *j.Journal, pass: *const Pass, deadline: i128) !void {
    try self.disk_mutex.lockUntil(deadline);
    defer self.disk_mutex.unlock();
    try j.healthy(self);
    const dir = try self.disk.dir.child("pins");
    defer dir.close();
    var leases = try pins.list(self.allocator, dir);
    defer leases.deinit(self.allocator);
    defer for (leases.items) |lease| lease.deinit();
    const old = self.disk.root.value.body;
    var retained: std.ArrayList(m.File) = .empty;
    defer retained.deinit(self.allocator);
    for (old.retired_files) |file| {
        try time.check(deadline);
        if (pins.protected(leases.items, file.path) or !pass.verified(file)) {
            if (pins.protected(leases.items, file.path) or try self.disk.dir.exists(file.path)) try retained.append(self.allocator, file);
            continue;
        }
        if (try self.disk.dir.exists(file.path)) try @import("directory.zig").remove(self.disk.dir, file.path);
    }
    var body = old;
    body.retired_files = retained.items;
    const root = try m.Root.make(self.allocator, body);
    errdefer root.deinit();
    try self.disk.install(root);
}
