const std = @import("std");
const j = @import("journal.zig");
const Identity = @import("identity.zig").Identity;
const State = @import("../record.zig").ReceiptState;
const time = @import("../../platform/time.zig");
pub const Stats = struct { queued_events: usize, queued_bytes: usize, maximum_events: usize = 1024, maximum_bytes: usize = 64 * 1024 * 1024, receipts: usize, maximum_receipts: usize = 1_000_000, committed_sequence: u64, failed: bool, closing: bool, stopped: bool, paused: bool };

pub fn status(self: *j.Journal, identity: Identity) State {
    if (!std.mem.eql(u8, &identity.generation, &self.disk.generation)) return .unknown;
    if (identity.sequence <= self.committed.load(.acquire)) return .committed;
    if (self.failed.load(.acquire) or self.disk.failure.load(.acquire)) return .failed;
    return .accepted; // ONLY for canonical/admitted identities, never arbitrary external input.
}

pub fn lookup(self: *j.Journal, operation: @import("uuid.zig").Uuid, deadline: i128) !?Identity {
    try self.mutex.lockUntil(deadline);
    defer self.mutex.unlock();
    self.ledger.expire(time.micros());
    const entry = self.ledger.entries.get(operation) orelse return null;
    return entry.identity;
}

pub fn flush(self: *j.Journal, deadline: i128) !u64 {
    try self.mutex.lockUntil(deadline);
    const target = self.next_sequence - 1;
    self.mutex.unlock();
    try wait(self, target, deadline);
    return target;
}

pub fn wait(self: *j.Journal, target: u64, deadline: i128) !void {
    while (self.committed.load(.acquire) < target) {
        if (self.failed.load(.acquire) or self.disk.failure.load(.acquire)) return error.WriterFailed;
        try time.check(deadline);
        time.sleep(100_000);
    }
    if (self.failed.load(.acquire) or self.disk.failure.load(.acquire)) return error.WriterFailed;
}

pub fn pause(self: *j.Journal, paused: bool, deadline: i128) !void {
    try self.mutex.lockUntil(deadline);
    defer self.mutex.unlock();
    try j.healthy(self);
    self.paused = paused;
}

pub fn shutdown(self: *j.Journal, deadline: i128) !void {
    try closeAdmission(self, deadline);
    while (!self.done.load(.acquire)) {
        try time.check(deadline);
        time.sleep(100_000);
    }
    if (self.thread) |thread| thread.join();
    self.thread = null;
    if (self.failed.load(.acquire) or self.disk.failure.load(.acquire)) return error.WriterFailed;
}

pub fn closeAdmission(self: *j.Journal, deadline: i128) !void {
    try self.mutex.lockUntil(deadline);
    defer self.mutex.unlock();
    self.paused = true;
    self.closing.store(true, .release); // Serialized with final admission, before any writer-empty exit.
}

pub fn stats(self: *j.Journal, deadline: i128) !Stats {
    try self.mutex.lockUntil(deadline);
    defer self.mutex.unlock();
    return .{ .queued_events = self.events, .queued_bytes = self.bytes, .receipts = self.ledger.entries.count(), .committed_sequence = self.committed.load(.acquire), .failed = self.failed.load(.acquire) or self.disk.failure.load(.acquire), .closing = self.closing.load(.acquire), .stopped = self.done.load(.acquire), .paused = self.paused };
}
