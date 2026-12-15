const std = @import("std");
const io = @import("io.zig");
const files = @import("files.zig");
const uuid = @import("uuid.zig");
const m = @import("manifest.zig");
pub const Disk = struct {
    allocator: std.mem.Allocator,
    dir: io.Dir,
    lock_fd: c_int,
    wal: c_int,
    root: m.Root,
    generation: uuid.Uuid,
    sequence: u64 = 0,
    failure: std.atomic.Value(bool) = .init(false),
    unsnapshotted_bytes: std.atomic.Value(u64) = .init(0),
    pub const open = openDisk;
    pub const close = closeDisk;
    pub const install = implInstall;
    pub const seal = implSeal;
};

fn openDisk(a: std.mem.Allocator, path: []const u8) !Disk {
    const dir = try io.Dir.open(path);
    errdefer dir.close();
    const owner_lock = try files.lock(dir, "writer.lock");
    errdefer _ = io.c.close(owner_lock);
    const existing = try dir.exists("manifest.v2.json");
    if (!existing) try interruptedFirstStart(a, dir);
    try marker(a, dir, existing);
    var root = if (existing) try files.loadRoot(a, dir) else try m.initial(a, try uuid.random());
    errdefer root.deinit();
    const generation = try uuid.parse(root.value.body.store_generation, false);
    const wal = try dir.file(root.value.body.active_path, !existing);
    errdefer _ = io.c.close(wal);
    if (existing) try files.verifyHeader(wal, generation) else {
        try files.header(wal, generation);
        try dir.sync();
        try files.publish(a, dir, root);
    }
    return .{ .allocator = a, .dir = dir, .lock_fd = owner_lock, .wal = wal, .root = root, .generation = generation };
}

/// No manifest: a new store, or a first start killed before it published one. Such a start
/// leaves at most `intent.v2` (possibly a prefix of its marker), a `journal.v2` holding no
/// more than its 24-byte header, and `pending-<uuid>` temporaries; those are removed and
/// the start begins again. A temporary name that is not a plain file is left as it is.
/// Anything else refuses the open and is left untouched.
fn interruptedFirstStart(a: std.mem.Allocator, dir: io.Dir) !void {
    const directory = @import("directory.zig");
    const list = try directory.names(a, dir, 8192);
    defer a.free(list);
    defer directory.freeNames(a, list);
    for (list) |name| {
        if (!try unwritten(dir, name)) return error.UnsupportedStorage;
    }
    for (list) |name| {
        if (std.mem.eql(u8, name, "writer.lock")) continue;
        if (std.mem.eql(u8, name, "intent.v2") and (try prefixOf(dir, name, "MFN-CI2\n", 0)).? == 8) continue;
        if (!try dir.plain(name)) continue;
        try directory.remove(dir, name);
    }
}

/// True for a file only a first start writes, holding nothing written after it.
fn unwritten(dir: io.Dir, name: []const u8) !bool {
    if (std.mem.eql(u8, name, "writer.lock")) return true;
    if (std.mem.eql(u8, name, "intent.v2")) return try prefixOf(dir, name, "MFN-CI2\n", 0) != null;
    if (std.mem.eql(u8, name, "journal.v2")) return try prefixOf(dir, name, files.magic, 16) != null;
    return @import("orphans.zig").ours(name, &@import("orphans.zig").temporary);
}

/// The file's length when it begins with as much of `expected` as it holds and is at most
/// `slack` bytes longer than `expected` (a journal header's 16-byte store generation); else null.
fn prefixOf(dir: io.Dir, name: []const u8, expected: []const u8, slack: usize) !?usize {
    const fd = try dir.file(name, false);
    defer _ = io.c.close(fd);
    var bytes: [24]u8 = undefined;
    const length = try io.readAt(fd, &bytes, 0);
    var beyond: [1]u8 = undefined;
    if (length == bytes.len and try io.readAt(fd, &beyond, 24) != 0) return null;
    const head = @min(length, expected.len);
    if (!std.mem.eql(u8, bytes[0..head], expected[0..head])) return null;
    if (length > expected.len + slack) return null;
    return length;
}

fn marker(a: std.mem.Allocator, dir: io.Dir, existing: bool) !void {
    const exists = try dir.exists("intent.v2");
    if (existing and !exists) return error.UnsupportedStorage;
    const fd = try dir.file("intent.v2", !exists);
    defer _ = io.c.close(fd);
    if (!exists) {
        try io.writeAll(fd, "MFN-CI2\n");
        try io.syncFd(fd);
        return dir.sync();
    }
    const bytes = try io.readAll(a, fd, 8);
    defer a.free(bytes);
    if (!std.mem.eql(u8, bytes, "MFN-CI2\n")) return error.UnsupportedStorage;
}

fn closeDisk(self: *Disk) void {
    self.root.deinit();
    _ = io.c.close(self.wal);
    _ = io.c.close(self.lock_fd);
    self.dir.close();
    self.* = undefined;
}

fn implInstall(self: *Disk, next: m.Root) !void {
    if (self.failure.load(.acquire)) return error.WriterFailed;
    files.publish(self.allocator, self.dir, next) catch |err| {
        self.failure.store(true, .release);
        return err;
    };
    self.root.deinit();
    self.root = next;
}

fn implSeal(self: *Disk) !void {
    if (self.failure.load(.acquire)) return error.WriterFailed;
    const old = self.root.value.body;
    if (self.sequence < old.active_starting_sequence) return;
    io.syncFd(self.wal) catch |err| {
        self.failure.store(true, .release); // Committed frames may not be durable: fence, as the writer does.
        return err;
    };
    const descriptor = try files.descriptor(self.dir, old.active_path);
    var arena = std.heap.ArenaAllocator.init(self.allocator);
    defer arena.deinit();
    var segments: std.ArrayList(m.Segment) = .empty;
    try segments.appendSlice(arena.allocator(), old.sealed_segments);
    try segments.append(arena.allocator(), .{ .file = descriptor, .starting_sequence = old.active_starting_sequence, .ending_sequence = self.sequence });
    const name = try std.fmt.allocPrint(arena.allocator(), "wal-{s}.v2", .{uuid.text(try uuid.random())});
    const fd = try self.dir.file(name, true);
    errdefer _ = io.c.close(fd);
    errdefer if (!self.failure.load(.acquire)) {
        @import("candidate.zig").remove(self.dir, name);
    };
    try files.header(fd, self.generation);
    try self.dir.sync();
    var body = old;
    body.active_path = name;
    body.active_starting_sequence = try std.math.add(u64, self.sequence, 1);
    body.sealed_segments = segments.items;
    const next = try m.Root.make(self.allocator, body);
    errdefer next.deinit();
    try implInstall(self, next);
    _ = io.c.close(self.wal);
    self.wal = fd;
}

pub fn prepareAppend(self: *Disk, sequence: u64, end: u64) !void {
    if (io.c.ftruncate(self.wal, @intCast(end)) != 0 or io.c.lseek(self.wal, @intCast(end), io.c.SEEK_SET) < 0) return io.failure();
    try io.syncFd(self.wal);
    self.sequence = sequence;
}
