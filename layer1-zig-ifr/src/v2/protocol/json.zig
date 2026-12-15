//! Bounded preflight before allocating a unique-key tree; then typed conversion.
const std = @import("std");
const Allocator = std.mem.Allocator;
const Value = std.json.Value;
pub const max_bytes = 10 * 1024 * 1024;
const Frame = struct { object: bool, items: usize = 0 };

pub fn parse(a: Allocator, body: []const u8) !std.json.Parsed(Value) {
    try preflight(a, body);
    return std.json.parseFromSlice(Value, a, body, .{
        .parse_numbers = false,
        .allocate = .alloc_always,
        .duplicate_field_behavior = .@"error",
    });
}

pub fn typed(comptime T: type, a: Allocator, value: Value) !T {
    try @import("shape.zig").check(T, value);
    return std.json.parseFromValueLeaky(T, a, value, .{});
}

pub fn preflight(a: Allocator, body: []const u8) !void {
    if (body.len == 0 or body.len > max_bytes or !std.unicode.utf8ValidateSlice(body)) return error.InvalidJson;
    var scanner = std.json.Scanner.initCompleteInput(a, body);
    defer scanner.deinit();
    var stack: [32]Frame = undefined;
    var depth: usize = 0;
    var nodes: usize = 0;
    while (true) {
        const token = try scanner.nextAllocMax(a, .alloc_if_needed, max_bytes);
        defer release(a, token);
        if (token == .end_of_document) return;
        if (token == .object_end or token == .array_end) {
            if (depth == 0) return error.InvalidJson;
            depth -= 1;
            continue;
        }
        if (try countNode(stack[0..depth])) nodes += 1;
        if (nodes > 65_536) return error.InvalidJson;
        if (token != .object_begin and token != .array_begin) continue;
        if (depth == stack.len) return error.InvalidJson;
        stack[depth] = .{ .object = token == .object_begin };
        depth += 1;
    }
}

fn countNode(stack: []Frame) !bool {
    if (stack.len == 0) return true;
    const parent = &stack[stack.len - 1];
    parent.items += 1;
    const limit: usize = if (parent.object) 256 else 8192;
    if (parent.items > limit) return error.InvalidJson;
    return !parent.object or parent.items % 2 == 0;
}

fn release(a: Allocator, token: std.json.Token) void {
    switch (token) {
        .allocated_string, .allocated_number => |bytes| a.free(bytes),
        else => {},
    }
}
