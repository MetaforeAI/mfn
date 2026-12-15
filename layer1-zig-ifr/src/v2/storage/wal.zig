//! Journal frames: length (u32 LE), its complement, CRC-32 of the body, then a stored body
//! (`body.zig`: marker, JSON length, JSON, binary attachment).
const std = @import("std");
const io = @import("io.zig");
const json = @import("../protocol/json.zig");
const stored = @import("body.zig");
pub const Event = struct { kind: enum { event } = .event, receipt: @import("../protocol/response.zig").Receipt, intent_hash: [32]u8, payload: std.json.Value };
pub const Commit = struct { kind: enum { commit } = .commit, sequence: u64, count: usize };
pub const Loaded = struct {
    allocator: std.mem.Allocator,
    owner: std.json.Parsed(std.json.Value),
    /// The frame's body; `attachment` points into it.
    bytes: []u8,
    attachment: []const u8,
    end: u64,
    pub fn deinit(self: Loaded) void {
        self.owner.deinit();
        self.allocator.free(self.bytes);
    }
};

/// One frame holding `record` as JSON and `attachment` as bytes after it.
pub fn encode(a: std.mem.Allocator, record: anytype, attachment: []const u8) ![]u8 {
    const body = try @import("../protocol/output.zig").encode(a, record, json.max_bytes);
    defer a.free(body);
    const length = try stored.size(body.len, attachment.len);
    const bytes = try a.alloc(u8, length + 12);
    stored.write(bytes[12..], .{ .json = body, .attachment = attachment });
    const prefix: u32 = @intCast(length);
    std.mem.writeInt(u32, bytes[0..4], prefix, .little);
    std.mem.writeInt(u32, bytes[4..8], ~prefix, .little);
    std.mem.writeInt(u32, bytes[8..12], std.hash.Crc32.hash(bytes[12..]), .little);
    return bytes;
}

/// null is an incomplete final frame, not permission to skip corrupt frames.
pub fn load(a: std.mem.Allocator, fd: c_int, offset: u64) !?Loaded {
    var header: [12]u8 = undefined;
    const count = try io.readAt(fd, &header, offset);
    if (count < header.len) return null;
    const length = std.mem.readInt(u32, header[0..4], .little);
    if (~length != std.mem.readInt(u32, header[4..8], .little) or length == 0 or length > stored.max_bytes) return error.CorruptStorage;
    const bytes = try a.alloc(u8, length);
    errdefer a.free(bytes);
    if (try io.readAt(fd, bytes, offset + 12) != bytes.len) {
        a.free(bytes);
        return null;
    }
    if (std.hash.Crc32.hash(bytes) != std.mem.readInt(u32, header[8..12], .little)) return error.CorruptStorage;
    const parts = try stored.split(bytes);
    return .{ .allocator = a, .owner = try json.parse(a, parts.json), .bytes = bytes, .attachment = parts.attachment, .end = offset + 12 + length };
}

pub fn event(loaded: Loaded) !Event {
    const result = try json.typed(Event, loaded.owner.arena.allocator(), loaded.owner.value);
    _ = try @import("identity.zig").Identity.from(result.receipt);
    if (result.receipt.state != .accepted) return error.CorruptStorage;
    return result;
}

pub fn kind(loaded: Loaded) ![]const u8 {
    if (loaded.owner.value != .object) return error.CorruptStorage;
    const tag = loaded.owner.value.object.get("kind") orelse return error.CorruptStorage;
    if (tag != .string) return error.CorruptStorage;
    return tag.string;
}
