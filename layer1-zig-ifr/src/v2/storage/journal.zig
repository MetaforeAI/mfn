//! Independent queue/ledger; writer disk I/O never holds admission/hot-state locks.
const std = @import("std");
const Mutex = @import("../../platform/mutex.zig").Mutex;
const Identity = @import("identity.zig").Identity;
pub const Queued = struct { frame: []u8, sequence: u64 };
pub const Journal = struct {
    allocator: std.mem.Allocator,
    disk: @import("disk.zig").Disk,
    disk_mutex: Mutex = .{},
    mutex: Mutex = .{},
    ledger: @import("ledger.zig").Ledger = .{},
    queue: [1024]?Queued = @splat(null),
    head: usize = 0,
    count: usize = 0,
    events: usize = 0,
    bytes: usize = 0,
    next_sequence: u64,
    epoch: @import("uuid.zig").Uuid,
    committed: std.atomic.Value(u64) = .init(0),
    failed: std.atomic.Value(bool) = .init(false),
    closing: std.atomic.Value(bool) = .init(false),
    done: std.atomic.Value(bool) = .init(false),
    /// Set when the owner closes: a checkpoint in progress stops at its next bounded step.
    cancel_checkpoints: std.atomic.Value(bool) = .init(false),
    paused: bool = false,
    thread: ?std.Thread = null,
    pub const start = @import("worker.zig").start;
    pub const probe = @import("admission.zig").probe;
    pub const admit = @import("admission.zig").admit;
    pub const lookup = @import("control.zig").lookup;
    pub const status = @import("control.zig").status;
    pub const flush = @import("control.zig").flush;
    pub const pause = @import("control.zig").pause;
    pub const shutdown = @import("control.zig").shutdown;
    pub const stats = @import("control.zig").stats;
};

pub fn healthy(self: *Journal) !void {
    if (self.failed.load(.acquire) or self.disk.failure.load(.acquire)) return error.WriterFailed;
    if (self.closing.load(.acquire)) return error.Closed;
}

pub fn destroy(self: *Journal) void {
    std.debug.assert(self.thread == null);
    for (self.queue) |slot| if (slot) |queued| self.allocator.free(queued.frame);
    self.ledger.deinit(self.allocator);
    self.disk.close();
    self.disk_mutex.deinit();
    self.mutex.deinit();
    self.allocator.destroy(self);
}

pub fn hint(self: *Journal, operation: @import("uuid.zig").Uuid) Identity {
    return .{ .generation = self.disk.generation, .epoch = self.epoch, .operation = operation, .sequence = self.next_sequence };
}
