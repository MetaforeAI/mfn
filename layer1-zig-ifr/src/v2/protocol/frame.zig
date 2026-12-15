//! One owned frame at a time. Coalesced remainders keep their receive timestamp.
const std = @import("std");
const Allocator = std.mem.Allocator;
const max_bytes = @import("json.zig").max_bytes;
pub const Frame = struct { bytes: []u8, first_byte_ns: i128 };
pub const Progress = struct { consumed: usize, frame: ?Frame = null };
pub const Decoder = struct {
    allocator: Allocator,
    header: [4]u8 = undefined,
    header_bytes: usize = 0,
    body: ?[]u8 = null,
    body_bytes: usize = 0,
    started_ns: ?i128 = null,
    failed: bool = false,
    pub const push = implPush;
    pub const deinit = destroy;
    pub const checkDeadline = implCheckDeadline;
};

fn implPush(self: *Decoder, input: []const u8, received_ns: i128, now_ns: i128) !Progress {
    if (self.failed) return error.PoisonedConnection;
    errdefer self.failed = true;
    if (received_ns > now_ns) return error.InvalidClock;
    if (input.len != 0 and self.started_ns == null) self.started_ns = received_ns;
    try implCheckDeadline(self, now_ns);
    if (input.len == 0) return .{ .consumed = 0 };
    var used: usize = 0;
    if (self.header_bytes != 4) used = try readHeader(self, input);
    const body = self.body orelse return .{ .consumed = used };
    const count = @min(body.len - self.body_bytes, input.len - used);
    @memcpy(body[self.body_bytes..][0..count], input[used..][0..count]);
    self.body_bytes += count;
    used += count;
    if (self.body_bytes != body.len) return .{ .consumed = used };
    const frame: Frame = .{ .bytes = body, .first_byte_ns = self.started_ns.? };
    self.body = null;
    self.body_bytes = 0;
    self.header_bytes = 0;
    self.started_ns = null;
    return .{ .consumed = used, .frame = frame };
}

fn readHeader(self: *Decoder, input: []const u8) !usize {
    const count = @min(4 - self.header_bytes, input.len);
    @memcpy(self.header[self.header_bytes..][0..count], input[0..count]);
    self.header_bytes += count;
    if (self.header_bytes != 4) return count;
    const length = std.mem.readInt(u32, &self.header, .little);
    if (length == 0 or length > max_bytes) return error.InvalidFrameLength;
    self.body = try self.allocator.alloc(u8, length);
    return count;
}

fn implCheckDeadline(self: *Decoder, now_ns: i128) !void {
    if (self.failed) return error.PoisonedConnection;
    const start = self.started_ns orelse return;
    if (now_ns - start < 5 * std.time.ns_per_s) return;
    self.failed = true;
    return error.FrameTimeout;
}

fn destroy(self: *Decoder) void {
    if (self.body) |body| self.allocator.free(body);
    self.* = undefined;
}

pub fn encode(a: Allocator, body: []const u8) ![]u8 {
    if (body.len == 0 or body.len > max_bytes) return error.InvalidFrameLength;
    const bytes = try a.alloc(u8, body.len + 4);
    std.mem.writeInt(u32, bytes[0..4], @intCast(body.len), .little);
    @memcpy(bytes[4..], body);
    return bytes;
}
