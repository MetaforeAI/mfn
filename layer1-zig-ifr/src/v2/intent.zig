//! MFN-CI2: canonical bytes and hash of a typed, default-normalized intent.
const std = @import("std");
const Allocator = std.mem.Allocator;
const Value = std.json.Value;
const Error = error{ InvalidIntent, OutOfMemory };
pub const max_bytes = 10 * 1024 * 1024;

pub fn encode(allocator: Allocator, item: Value) Error![]u8 {
    var output = Encoder{ .allocator = allocator };
    errdefer output.bytes.deinit(allocator);
    try emit(&output, "MFN-CI2\x00");
    try value(&output, item, 0);
    return output.bytes.toOwnedSlice(allocator);
}

pub fn hash(allocator: Allocator, item: Value) Error![32]u8 {
    const bytes = try encode(allocator, item);
    defer allocator.free(bytes);
    var result: [32]u8 = undefined;
    std.crypto.hash.sha2.Sha256.hash(bytes, &result, .{});
    return result;
}

const Encoder = struct {
    allocator: Allocator,
    bytes: std.ArrayList(u8) = .empty,
};

fn emit(self: *Encoder, bytes: []const u8) Error!void {
    if (bytes.len > max_bytes - self.bytes.items.len) return error.InvalidIntent;
    try self.bytes.appendSlice(self.allocator, bytes);
}

fn header(self: *Encoder, tag: u8, length: usize) Error!void {
    if (length > std.math.maxInt(u32)) return error.InvalidIntent;
    var bytes: [5]u8 = undefined;
    bytes[0] = tag;
    std.mem.writeInt(u32, bytes[1..5], @intCast(length), .big);
    try emit(self, &bytes);
}

fn number(self: *Encoder, tag: u8, bits: u64) Error!void {
    var bytes: [9]u8 = undefined;
    bytes[0] = tag;
    std.mem.writeInt(u64, bytes[1..9], bits, .big);
    try emit(self, &bytes);
}

fn string(self: *Encoder, text: []const u8) Error!void {
    if (!std.unicode.utf8ValidateSlice(text)) return error.InvalidIntent;
    try header(self, 6, text.len);
    try emit(self, text);
}

fn integer(self: *Encoder, number_value: i64) Error!void {
    try number(self, if (number_value < 0) 3 else 4, @bitCast(number_value));
}

fn floating(self: *Encoder, number_value: f64) Error!void {
    if (!std.math.isFinite(number_value)) return error.InvalidIntent;
    try number(self, 5, @bitCast(number_value));
}

fn numericText(self: *Encoder, text: []const u8) Error!void {
    if (std.mem.indexOfAny(u8, text, ".eE") != null) {
        try floating(self, std.fmt.parseFloat(f64, text) catch return error.InvalidIntent);
        return;
    }
    if (std.mem.startsWith(u8, text, "-")) {
        try integer(self, std.fmt.parseInt(i64, text, 10) catch return error.InvalidIntent);
        return;
    }
    try number(self, 4, std.fmt.parseInt(u64, text, 10) catch return error.InvalidIntent);
}

fn value(self: *Encoder, item: Value, depth: u8) Error!void {
    if (depth > 32) return error.InvalidIntent;
    switch (item) {
        .null => try emit(self, &.{0}),
        .bool => |boolean| try emit(self, &.{if (boolean) 2 else 1}),
        .integer => |number_value| try integer(self, number_value),
        .float => |number_value| try floating(self, number_value),
        .number_string => |text| try numericText(self, text),
        .string => |text| try string(self, text),
        .array => |items| try array(self, items.items, depth),
        .object => |items| try object(self, items, depth),
    }
}

fn array(self: *Encoder, items: []const Value, depth: u8) Error!void {
    try header(self, 7, items.len);
    for (items) |item| try value(self, item, depth + 1);
}

fn object(self: *Encoder, items: std.json.ObjectMap, depth: u8) Error!void {
    try header(self, 8, items.count());
    const keys = try self.allocator.alloc([]const u8, items.count());
    defer self.allocator.free(keys);
    @memcpy(keys, items.keys());
    std.sort.heap([]const u8, keys, {}, keyLess);
    for (keys) |key| {
        try string(self, key);
        try value(self, items.get(key).?, depth + 1);
    }
}

fn keyLess(_: void, left: []const u8, right: []const u8) bool {
    return std.mem.order(u8, left, right) == .lt;
}
