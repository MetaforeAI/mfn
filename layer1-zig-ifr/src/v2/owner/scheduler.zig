//! Background checkpoints: due after five minutes or 256 MiB of unsnapshotted journal.
//! A failure that leaves the published state intact is retried with bounded backoff;
//! corruption, or a failure the storage layer marked uncertain (`disk.failure`), fences.
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");
const second: i128 = std.time.ns_per_s;
const longest_backoff: i128 = 300 * second;

pub fn run(self: *Engine) void {
    defer self.scheduler_done.store(true, .release);
    var retry_at: i128 = 0;
    var backoff: i128 = second;
    while (!self.scheduler_stop.load(.acquire)) {
        time.sleep(10 * std.time.ns_per_ms);
        if (!self.initialized.load(.acquire)) continue;
        if (self.scheduler_stop.load(.acquire)) return;
        if (self.journal.failed.load(.acquire) or self.journal.disk.failure.load(.acquire)) return;
        const now = time.nanoTimestamp();
        if (now < retry_at or !due(self, now)) continue;
        const checkpoint = @import("snapshots.zig").scheduled(self, now + 300 * second) catch |err| {
            if (err == error.Closed and self.scheduler_stop.load(.acquire)) return;
            if (fatal(self, err)) return fence(self);
            retry_at = time.nanoTimestamp() + (if (err == error.Locked) second else backoff);
            if (err != error.Locked) backoff = @min(backoff * 2, longest_backoff);
            continue;
        };
        checkpoint.deinit();
        backoff = second;
        // Leave snapshot.lock free at least as long as this job held it, so an owner
        // that polls for it is not starved by a writer that is due again at once.
        const finished = time.nanoTimestamp();
        retry_at = finished + (finished - now);
    }
}

fn due(self: *Engine, now: i128) bool {
    const unsnapshotted = self.journal.disk.unsnapshotted_bytes.load(.acquire);
    if (unsnapshotted == 0) return false;
    return now - self.last_checkpoint_ns.load(.acquire) >= 300 * second or unsnapshotted >= 256 * 1024 * 1024;
}

/// Corrupt or unreadable committed sources, or a publication whose outcome is uncertain.
fn fatal(self: *Engine, err: anyerror) bool {
    if (self.journal.failed.load(.acquire) or self.journal.disk.failure.load(.acquire)) return true;
    return switch (err) {
        error.CorruptStorage, error.UnsupportedStorage, error.OutdatedStoreFormat, error.NotFound, error.WriterFailed => true,
        else => false,
    };
}

fn fence(self: *Engine) void {
    self.scheduler_failed.store(true, .release);
    self.journal.disk.failure.store(true, .release);
}
