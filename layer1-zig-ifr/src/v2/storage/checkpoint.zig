//! Reconstruct committed immutable sources, never copy pending hot state.
//! The journal lock is held only to seal and capture the sources, to publish and to
//! collect; hashing and building run without it, so the writer and pins proceed.
const std = @import("std");
const j = @import("journal.zig");
const m = @import("manifest.zig");
const view = @import("view.zig");
const io = @import("io.zig");
const time = @import("../../platform/time.zig");

/// How a reconstruction meets `snapshot.lock` held by another job.
pub const Wait = enum { once, until_deadline };

pub fn capture(self: *j.Journal, deadline: i128) !view.View {
    try j.healthy(self);
    const source = try sources(self, deadline);
    errdefer source.close();
    try source.verify(&self.cancel_checkpoints);
    return source;
}

fn sources(self: *j.Journal, deadline: i128) !view.View {
    try self.disk_mutex.lockUntil(deadline);
    defer self.disk_mutex.unlock();
    try j.healthy(self);
    try self.disk.seal();
    return view.View.openUnverified(self.allocator, self.disk.dir, self.disk.root.value.body);
}

pub fn reconstruct(self: *j.Journal, engine_root: io.Dir, wait: Wait, deadline: i128) !m.Root {
    try time.check(deadline);
    const job = try @import("files.zig").lockUntil(engine_root, "snapshot.lock", if (wait == .once) 0 else deadline, &self.cancel_checkpoints);
    defer _ = io.c.close(job);
    const source = try capture(self, deadline);
    defer source.close();
    const snapshot = try @import("builder.zig").build(self, source, deadline);
    defer @import("builder.zig").freeSnapshot(self.allocator, snapshot);
    var published = false;
    errdefer if (!published and !self.disk.failure.load(.acquire)) {
        @import("candidate.zig").remove(self.disk.dir, snapshot.file.path);
    };
    try publish(self, snapshot, deadline);
    published = true;
    try @import("pins.zig").collect(self, deadline);
    try self.disk_mutex.lockUntil(deadline);
    defer self.disk_mutex.unlock();
    return m.Root.make(self.allocator, self.disk.root.value.body);
}

fn publish(self: *j.Journal, snapshot: m.Snapshot, deadline: i128) !void {
    try self.disk_mutex.lockUntil(deadline);
    defer self.disk_mutex.unlock();
    try j.healthy(self);
    if (self.cancel_checkpoints.load(.acquire)) return error.Closed;
    const old = self.disk.root.value.body;
    if (old.snapshot) |previous| if (previous.covered_sequence > snapshot.covered_sequence) return error.CorruptStorage;
    var arena = std.heap.ArenaAllocator.init(self.allocator);
    defer arena.deinit();
    var retired: std.ArrayList(m.File) = .empty;
    try retired.appendSlice(arena.allocator(), old.retired_files);
    if (old.snapshot) |previous| try retired.append(arena.allocator(), previous.file);
    var retained: std.ArrayList(m.Segment) = .empty;
    var collected_bytes: u64 = 0;
    for (old.sealed_segments) |segment| {
        if (segment.ending_sequence <= snapshot.covered_sequence) {
            try retired.append(arena.allocator(), segment.file);
            collected_bytes += segment.file.bytes - 24;
        } else try retained.append(arena.allocator(), segment);
    }
    var body = old;
    body.snapshot = snapshot;
    body.retired_files = retired.items;
    body.sealed_segments = retained.items;
    const next = try m.Root.make(self.allocator, body);
    errdefer next.deinit();
    try time.check(deadline);
    try self.disk.install(next);
    const count = self.disk.unsnapshotted_bytes.load(.acquire);
    self.disk.unsnapshotted_bytes.store(count -| collected_bytes, .release);
}
