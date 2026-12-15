//! Shared scheduler/admin metrics and timing, counting real snapshot attempts.
//! The owner barrier is held only for the flush that fixes the boundary; the
//! reconstruction runs without it, so flush, pause, resume, pin and release proceed.
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");
const checkpoint = @import("../storage/checkpoint.zig");
const Root = @import("../storage/manifest.zig").Root;

/// `admin.snapshot`: waits for `snapshot.lock` until its deadline.
pub fn create(self: *Engine, deadline: i128) !Root {
    return run(self, .until_deadline, deadline);
}

/// The scheduler's: tries `snapshot.lock` once.
pub fn scheduled(self: *Engine, deadline: i128) !Root {
    return run(self, .once, deadline);
}

fn run(self: *Engine, wait: checkpoint.Wait, deadline: i128) !Root {
    {
        try self.barriers.lockUntil(deadline);
        defer self.barriers.unlock();
        _ = try @import("barriers.zig").flushLocked(self, deadline);
    }
    _ = self.snapshot_requests.fetchAdd(1, .acq_rel);
    defer _ = self.snapshot_requests.fetchSub(1, .release);
    const root = checkpoint.reconstruct(self.journal, self.root, wait, deadline) catch |err| {
        if (err != error.Closed or !self.scheduler_stop.load(.acquire)) _ = self.snapshot_failures.fetchAdd(1, .monotonic);
        if (err != error.Closed and err != error.Locked and err != error.Deadline) self.snapshot_failed.store(true, .release);
        return err;
    };
    self.snapshot_failed.store(false, .release);
    self.last_checkpoint_ns.store(@intCast(time.nanoTimestamp()), .release);
    _ = self.snapshot_successes.fetchAdd(1, .monotonic);
    return root;
}
