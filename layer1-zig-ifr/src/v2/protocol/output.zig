//! Count before allocating; escaping cannot create an unbounded response buffer.
const std = @import("std");

pub fn encode(a: std.mem.Allocator, item: anytype, limit: usize) ![]u8 {
    const length = try measure(item, limit);
    const bytes = try a.alloc(u8, length);
    errdefer a.free(bytes);
    var writer = std.Io.Writer.fixed(bytes);
    try std.json.Stringify.value(item, .{ .emit_null_optional_fields = true }, &writer);
    std.debug.assert(writer.end == bytes.len);
    return bytes;
}

pub fn measure(item: anytype, limit: usize) !usize {
    var buffer: [1024]u8 = undefined;
    var counter = std.Io.Writer.Discarding.init(&buffer);
    try std.json.Stringify.value(item, .{ .emit_null_optional_fields = true }, &counter.writer);
    const length = counter.fullCount();
    if (length == 0 or length > limit) return error.ResponseTooLarge;
    return @intCast(length);
}
