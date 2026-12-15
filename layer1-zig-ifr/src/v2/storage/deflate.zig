//! Lossless content compression for layer 1's stored records: raw DEFLATE (RFC 1951), no
//! container. Zig's standard library compresses; `inflate.zig` decodes, bounded. The caller keeps
//! the original length and a CRC-32 beside the stored bytes; inflation is bounded by that length
//! before anything is allocated.
const std = @import("std");
const flate = std.compress.flate;

/// The largest content a stored record may state: a memory arrives in one 10 MiB v2 frame.
pub const max_content_bytes: usize = @import("../protocol/json.zig").max_bytes;

/// The compressed form of `input`, or null when it would not be smaller than `input`.
pub fn compress(a: std.mem.Allocator, input: []const u8) !?[]u8 {
    if (input.len < 2 or input.len > max_content_bytes) return null;
    // Room for a stored-block fallback inside the encoder; anything not smaller is discarded.
    const output = try a.alloc(u8, input.len + input.len / 1024 + 64);
    defer a.free(output);
    const window = try a.alloc(u8, flate.max_window_len);
    defer a.free(window);
    const encoder = try a.create(flate.Compress);
    defer a.destroy(encoder);
    var sink: std.Io.Writer = .fixed(output);
    encoder.* = flate.Compress.init(&sink, window, .raw, .default) catch return null;
    encoder.writer.writeAll(input) catch return null;
    encoder.finish() catch return null;
    if (sink.end >= input.len) return null;
    return try a.dupe(u8, sink.buffered());
}

/// Exactly `length` bytes from a raw DEFLATE stream that must end at the end of `stored`.
/// A stated length over the content limit is refused before allocation; a stream that is
/// malformed, ends early, produces more or fewer bytes, or leaves input unread is corrupt.
pub fn inflate(a: std.mem.Allocator, stored: []const u8, length: u64) ![]u8 {
    if (length == 0 or length > max_content_bytes or stored.len == 0) return error.CorruptStorage;
    const output = try a.alloc(u8, @intCast(length));
    errdefer a.free(output);
    try @import("inflate.zig").decode(stored, output);
    return output;
}
