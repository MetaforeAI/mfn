//! One per-layer native/embedded owner; all canonical mutation goes through WAL.
const std = @import("std");
const io = @import("../storage/io.zig");
const Mutex = @import("../../platform/mutex.zig").Mutex;
const Journal = @import("../storage/journal.zig").Journal;
pub const Engine = struct {
    allocator: std.mem.Allocator,
    root: io.Dir,
    journal: *Journal,
    registry: *@import("../store/state.zig").Registry,
    barriers: Mutex = .{},
    gate: Mutex = .{},
    lifecycle: Mutex = .{},
    active: usize = 0,
    closing: bool = false,
    cpu: std.atomic.Value(usize) = .init(0),
    initialized: std.atomic.Value(bool) = .init(false),
    scheduler_stop: std.atomic.Value(bool) = .init(false),
    scheduler_done: std.atomic.Value(bool) = .init(false),
    scheduler_failed: std.atomic.Value(bool) = .init(false),
    snapshot_failed: std.atomic.Value(bool) = .init(false),
    scheduler: ?std.Thread = null,
    snapshot_successes: std.atomic.Value(u64) = .init(0),
    snapshot_failures: std.atomic.Value(u64) = .init(0),
    snapshot_requests: std.atomic.Value(usize) = .init(0),
    last_checkpoint_ns: std.atomic.Value(u64) = .init(0),
    runtime_failed: std.atomic.Value(bool) = .init(false),
    peer_failures: std.atomic.Value(u64) = .init(0),
    internal_failures: std.atomic.Value(u64) = .init(0),
    rejected_connections: std.atomic.Value(u64) = .init(0),
    pub const open = openEngine;
    pub const shutdown = @import("lifecycle.zig").shutdown;
    pub const destroy = @import("lifecycle.zig").destroy;
    pub const execute = @import("dispatch.zig").execute;
    pub const admitExpiry = @import("expiry.zig").admit;
    pub const completeExpiry = @import("expiry.zig").complete;
};

fn openEngine(a: std.mem.Allocator, root_path: []const u8) !*Engine {
    const root = try io.Dir.open(root_path);
    errdefer root.close();
    const path = try std.fmt.allocPrint(a, "{s}/layer1", .{root_path});
    defer a.free(path);
    const recovered = try @import("recovery.zig").open(a, path);
    errdefer @import("../storage/journal.zig").destroy(recovered.journal);
    errdefer recovered.registry.deinit();
    const self = try a.create(Engine);
    errdefer a.destroy(self);
    self.* = .{ .allocator = a, .root = root, .journal = recovered.journal, .registry = recovered.registry };
    self.last_checkpoint_ns.store(@intCast(@import("../../platform/time.zig").nanoTimestamp()), .release);
    self.scheduler = try std.Thread.spawn(.{}, @import("scheduler.zig").run, .{self});
    errdefer {
        self.scheduler_stop.store(true, .release);
        self.scheduler.?.join(); // Not initialized: scheduler cannot perform I/O.
    }
    try self.journal.start();
    self.initialized.store(true, .release);
    return self;
}
