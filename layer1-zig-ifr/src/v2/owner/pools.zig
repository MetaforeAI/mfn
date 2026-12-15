const std = @import("std");
const Engine = @import("engine.zig").Engine;
pub fn list(self: *Engine, page: @import("../protocol/payload.zig").Page, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    var names: [101][]const u8 = undefined;
    var count: usize = 0;
    var iterator = self.registry.pools.keyIterator();
    while (iterator.next()) |name| {
        try @import("../../platform/time.zig").check(deadline);
        if (page.after) |after| if (std.mem.order(u8, name.*, after) != .gt) continue;
        offer(&names, &count, page.top_k + 1, name.*);
    }
    const more = count > page.top_k;
    const used = @min(count, page.top_k);
    const next_cursor: ?[]const u8 = if (more) names[used - 1] else null;
    return @import("values.zig").owned(a, .{ .pools = names[0..used], .next_cursor = next_cursor });
}

fn offer(names: *[101][]const u8, count: *usize, limit: usize, name: []const u8) void {
    var index = count.*;
    if (index == limit) {
        if (std.mem.order(u8, name, names[index - 1]) != .lt) return;
        index -= 1;
    } else count.* += 1;
    while (index > 0 and std.mem.order(u8, names[index - 1], name) == .gt) : (index -= 1) names[index] = names[index - 1];
    names[index] = name;
}
