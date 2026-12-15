const std = @import("std");
pub fn owned(a: std.mem.Allocator, item: anytype) !std.json.Value {
    const bytes = try @import("../protocol/output.zig").encode(a, item, @import("../protocol/json.zig").max_bytes);
    return std.json.parseFromSliceLeaky(std.json.Value, a, bytes, .{ .parse_numbers = false, .allocate = .alloc_always });
}
