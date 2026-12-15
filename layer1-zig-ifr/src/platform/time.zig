const std = @import("std");
const c = @import("c.zig").c;

pub fn nanoTimestamp() i128 {
    return clock(c.CLOCK_MONOTONIC);
}

pub fn timestamp() i64 {
    return @intCast(@divFloor(clock(c.CLOCK_REALTIME), std.time.ns_per_s));
}

pub fn micros() u64 {
    return @intCast(@divFloor(clock(c.CLOCK_REALTIME), std.time.ns_per_us));
}

pub fn check(deadline_ns: i128) !void {
    if (nanoTimestamp() >= deadline_ns) return error.Deadline;
}

fn clock(kind: c.clockid_t) i128 {
    var value: c.struct_timespec = undefined;
    std.debug.assert(c.clock_gettime(kind, &value) == 0);
    return @as(i128, value.tv_sec) * std.time.ns_per_s + value.tv_nsec;
}

pub fn sleep(nanoseconds: u64) void {
    var value: c.struct_timespec = .{
        .tv_sec = @intCast(nanoseconds / std.time.ns_per_s),
        .tv_nsec = @intCast(nanoseconds % std.time.ns_per_s),
    };
    while (c.nanosleep(&value, &value) != 0) {
        if (c.__errno_location().* != c.EINTR) return;
    }
}
