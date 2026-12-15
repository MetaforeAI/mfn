const std = @import("std");
const Attention = @import("../record.zig").Attention;

pub fn decay(value: Attention, now: u64) f64 {
    const elapsed: f64 = @floatFromInt(now -| value.updated_at_us);
    return value.activation * std.math.pow(f64, 0.5, elapsed / @as(f64, @floatFromInt(value.half_life_us)));
}

pub fn reinforce(value: *Attention, now: u64) void {
    const activation = decay(value.*, now);
    value.activation = @min(1, activation + 0.2 * (1 - activation));
    value.updated_at_us = @max(value.updated_at_us, now);
}

pub fn expired(retention: @import("../record.zig").Retention, now: u64) bool {
    return !retention.pinned and if (retention.expires_at_us) |expiry| expiry <= now else false;
}
