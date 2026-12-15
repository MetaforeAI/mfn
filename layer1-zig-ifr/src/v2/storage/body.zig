//! Layer 1's stored body, used by every journal frame and every canonical checkpoint row:
//! one marker byte, the JSON length (u32 little-endian), the JSON, then a binary attachment
//! (a record's stored content and its little-endian f32 embedding; empty for anything else).
//! Stored format 1 kept a bare JSON body; it always began with `{` and is refused, never read.
const std = @import("std");
const json = @import("../protocol/json.zig");

/// Stored format 2.
pub const marker: u8 = 0x02;
pub const header_bytes = 5;
/// The largest attachment: content at the content limit plus up to 4 x 8192 primary f32 and context f16 vectors.
pub const max_attachment_bytes = @import("deflate.zig").max_content_bytes + 4 * 8192 * 6;
/// The largest stored body, JSON and attachment together.
pub const max_bytes = json.max_bytes + 256 * 1024;
pub const Parts = struct { json: []const u8, attachment: []const u8 };

pub fn size(json_bytes: usize, attachment_bytes: usize) !usize {
    if (json_bytes == 0 or json_bytes > json.max_bytes or attachment_bytes > max_attachment_bytes) return error.ResponseTooLarge;
    const total = header_bytes + json_bytes + attachment_bytes;
    if (total > max_bytes) return error.ResponseTooLarge;
    return total;
}

/// Writes a body of exactly `size(parts)` bytes into `destination`.
pub fn write(destination: []u8, parts: Parts) void {
    std.debug.assert(destination.len == header_bytes + parts.json.len + parts.attachment.len);
    destination[0] = marker;
    std.mem.writeInt(u32, destination[1..5], @intCast(parts.json.len), .little);
    @memcpy(destination[header_bytes..][0..parts.json.len], parts.json);
    @memcpy(destination[header_bytes + parts.json.len ..], parts.attachment);
}

pub fn encode(a: std.mem.Allocator, parts: Parts) ![]u8 {
    const bytes = try a.alloc(u8, try size(parts.json.len, parts.attachment.len));
    write(bytes, parts);
    return bytes;
}

/// The JSON and attachment of a stored body. A body of stored format 1 is
/// `OutdatedStoreFormat`; anything else that is not a whole format 2 body is corrupt.
pub fn split(bytes: []const u8) !Parts {
    if (bytes.len == 0 or bytes.len > max_bytes) return error.CorruptStorage;
    if (bytes[0] == '{') return error.OutdatedStoreFormat;
    if (bytes[0] != marker or bytes.len <= header_bytes) return error.CorruptStorage;
    const length = std.mem.readInt(u32, bytes[1..5], .little);
    if (length == 0 or length > json.max_bytes or length > bytes.len - header_bytes) return error.CorruptStorage;
    const parts: Parts = .{ .json = bytes[header_bytes..][0..length], .attachment = bytes[header_bytes + length ..] };
    if (parts.attachment.len > max_attachment_bytes) return error.CorruptStorage;
    return parts;
}
