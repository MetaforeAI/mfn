const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Journal = @import("../storage/control.zig").Stats;
pub const State = struct { ready: bool, writer: bool, snapshots: bool, runtime: bool, recovery: bool, blockers: []const []const u8 };

pub fn observe(self: *Engine, journal: Journal, a: std.mem.Allocator) !State {
    const writer = !journal.failed and !journal.closing and !journal.stopped;
    const snapshots = !self.scheduler_failed.load(.acquire) and !self.snapshot_failed.load(.acquire);
    const runtime = !self.runtime_failed.load(.acquire);
    const recovery = self.initialized.load(.acquire);
    var blockers: [5][]const u8 = undefined;
    var count: usize = 0;
    for ([_]struct { healthy: bool, reason: []const u8 }{
        .{ .healthy = writer, .reason = "writer_unhealthy" },
        .{ .healthy = !journal.paused, .reason = "admission_paused" },
        .{ .healthy = snapshots, .reason = "snapshot_unhealthy" },
        .{ .healthy = runtime, .reason = "runtime_unhealthy" },
        .{ .healthy = recovery, .reason = "recovery_incomplete" },
    }) |item| {
        if (!item.healthy) {
            blockers[count] = item.reason;
            count += 1;
        }
    }
    return .{ .ready = count == 0, .writer = writer, .snapshots = snapshots, .runtime = runtime, .recovery = recovery, .blockers = try a.dupe([]const u8, blockers[0..count]) };
}
