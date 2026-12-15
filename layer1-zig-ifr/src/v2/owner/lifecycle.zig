const std = @import("std");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");

pub fn enter(self: *Engine, deadline: i128) !void {
    try self.lifecycle.lockUntil(deadline);
    defer self.lifecycle.unlock();
    if (self.closing) return error.Closed;
    if (self.active >= 16) return error.Overloaded;
    self.active += 1;
}

pub fn leave(self: *Engine) void {
    self.lifecycle.lock();
    defer self.lifecycle.unlock();
    self.active -= 1;
}

pub fn shutdown(self: *Engine, deadline: i128) !void {
    try closeAdmission(self, deadline);
    self.scheduler_stop.store(true, .release);
    while (true) {
        try self.lifecycle.lockUntil(deadline);
        const active = self.active;
        self.lifecycle.unlock();
        if (active == 0) break;
        time.sleep(100_000);
    }
    while (!self.scheduler_done.load(.acquire)) {
        try time.check(deadline);
        time.sleep(100_000);
    }
    if (self.scheduler) |thread| thread.join();
    self.scheduler = null;
    try self.barriers.lockUntil(deadline);
    defer self.barriers.unlock();
    try self.journal.shutdown(deadline);
    if (self.registry.budget.held_views.load(.acquire) != 0) return error.OutstandingViews;
    if (self.scheduler_failed.load(.acquire)) return error.SchedulerFailed;
    if (self.runtime_failed.load(.acquire)) return error.RuntimeFailed;
}

pub fn closeAdmission(self: *Engine, deadline: i128) !void {
    self.scheduler_stop.store(true, .release);
    self.journal.cancel_checkpoints.store(true, .release); // A checkpoint in progress stops and publishes nothing.
    try self.lifecycle.lockUntil(deadline);
    self.closing = true;
    self.lifecycle.unlock();
    try self.gate.lockUntil(deadline);
    self.gate.unlock();
}

/// Resource release is NOT a clean-shutdown claim. Failed writers may be destroyed
/// only after every owned task has actually stopped; stalled tasks retain leases.
pub fn destroy(self: *Engine) !void {
    self.lifecycle.lock();
    const safe = self.closing and self.active == 0 and self.scheduler == null and self.journal.thread == null;
    self.lifecycle.unlock();
    if (!safe) return error.Busy;
    if (self.registry.budget.held_views.load(.acquire) != 0) return error.Busy;
    self.registry.deinit();
    @import("../storage/journal.zig").destroy(self.journal);
    self.root.close();
    self.gate.deinit();
    self.lifecycle.deinit();
    self.barriers.deinit();
    self.allocator.destroy(self);
}
