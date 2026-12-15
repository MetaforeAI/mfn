const std = @import("std");
const io = @import("io.zig");
const m = @import("manifest.zig");
pub const Boundary = struct { store_generation: []const u8, sequence: u64 };
pub const View = struct {
    allocator: std.mem.Allocator,
    root: m.Root,
    files: []c_int,
    snapshot: ?c_int,
    pub const open = openView;
    pub const openUnverified = openFiles;
    pub const verify = verifyFiles;
    pub const close = closeView;
    pub const replay = implReplay;
};

fn openView(a: std.mem.Allocator, dir: io.Dir, body: m.Body) !View {
    const self = try openFiles(a, dir, body);
    errdefer self.close();
    try verifyFiles(self, null);
    return self;
}

/// Opens every file `body` names without reading them. The open descriptors pin the
/// inodes, so a caller may release the journal lock and `verify` afterwards.
fn openFiles(a: std.mem.Allocator, dir: io.Dir, body: m.Body) !View {
    const root = try m.Root.make(a, body);
    errdefer root.deinit();
    const fds = try a.alloc(c_int, body.sealed_segments.len + 1);
    errdefer a.free(fds);
    var opened: usize = 0;
    errdefer for (fds[0..opened]) |fd| {
        _ = io.c.close(fd);
    };
    for (body.sealed_segments) |segment| {
        fds[opened] = try dir.file(segment.file.path, false);
        opened += 1;
    }
    fds[opened] = try dir.file(body.active_path, false);
    opened += 1;
    const snapshot = if (body.snapshot) |descriptor| try dir.file(descriptor.file.path, false) else null;
    return .{ .allocator = a, .root = root, .files = fds, .snapshot = snapshot };
}

/// Hashes the sealed segments and the checkpoint: immutable once published, never the active file.
fn verifyFiles(self: View, cancel: @import("files.zig").Cancel) !void {
    const body = self.root.value.body;
    for (body.sealed_segments, self.files[0..body.sealed_segments.len]) |segment, fd| try @import("files.zig").verifyUnless(fd, segment.file, cancel);
    if (self.snapshot) |fd| try @import("files.zig").verifyUnless(fd, body.snapshot.?.file, cancel);
}

fn closeView(self: View) void {
    for (self.files) |fd| {
        _ = io.c.close(fd);
    }
    if (self.snapshot) |fd| {
        _ = io.c.close(fd);
    }
    self.allocator.free(self.files);
    self.root.deinit();
}

fn implReplay(self: View, active: bool, consumer: anytype) !@import("scan.zig").Report {
    const body = self.root.value.body;
    const generation = try @import("uuid.zig").parse(body.store_generation, false);
    var report: @import("scan.zig").Report = .{ .sequence = if (body.snapshot) |snapshot| snapshot.covered_sequence else 0, .end = 24 };
    for (body.sealed_segments, self.files[0..body.sealed_segments.len]) |segment, fd| {
        report = try @import("scan.zig").replay(self.allocator, fd, generation, segment.starting_sequence, segment.ending_sequence, consumer);
    }
    if (active) report = try @import("scan.zig").replay(self.allocator, self.files[self.files.len - 1], generation, body.active_starting_sequence, null, consumer);
    return report;
}
