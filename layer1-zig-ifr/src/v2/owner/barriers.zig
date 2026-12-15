const std = @import("std");
const Engine = @import("engine.zig").Engine;

/// Caller holds the barrier while synchronizing journal admissions.
pub fn flushLocked(self: *Engine, deadline: i128) !u64 {
    return self.journal.flush(deadline);
}

pub fn flush(self: *Engine, deadline: i128) !u64 {
    try self.barriers.lockUntil(deadline);
    defer self.barriers.unlock();
    return flushLocked(self, deadline);
}

pub fn pause(self: *Engine, paused: bool, deadline: i128) !void {
    try self.barriers.lockUntil(deadline);
    defer self.barriers.unlock();
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    try self.journal.pause(paused, deadline);
}
