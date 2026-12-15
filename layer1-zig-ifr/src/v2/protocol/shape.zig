//! std.json accepts quoted numbers; the shared wire contract does not.
const std = @import("std");
const Value = std.json.Value;

pub fn check(comptime T: type, value: Value) error{InvalidJson}!void {
    if (T == Value) return;
    if (T == std.json.ArrayHashMap([]const u8)) return stringMap(value);
    switch (@typeInfo(T)) {
        .int => if (value != .number_string or std.mem.indexOfAny(u8, value.number_string, ".eE") != null) return error.InvalidJson,
        .float => if (value != .number_string) return error.InvalidJson,
        .bool => if (value != .bool) return error.InvalidJson,
        .@"enum" => if (value != .string) return error.InvalidJson,
        .optional => |info| if (value != .null) try check(info.child, value),
        .pointer => |info| try slice(info.child, value),
        .array => |info| {
            if (value != .array or value.array.items.len != info.len) return error.InvalidJson;
            for (value.array.items) |item| try check(info.child, item);
        },
        .@"struct" => try object(T, value),
        else => @compileError("unsupported wire type " ++ @typeName(T)),
    }
}

fn slice(comptime Child: type, value: Value) error{InvalidJson}!void {
    if (Child == u8) {
        if (value != .string) return error.InvalidJson;
        return;
    }
    if (value != .array) return error.InvalidJson;
    for (value.array.items) |item| try check(Child, item);
}

fn object(comptime T: type, value: Value) error{InvalidJson}!void {
    if (value != .object) return error.InvalidJson;
    inline for (@typeInfo(T).@"struct".fields) |field| {
        if (value.object.get(field.name)) |item| try check(field.type, item);
    }
}

fn stringMap(value: Value) !void {
    if (value != .object) return error.InvalidJson;
    for (value.object.values()) |item| if (item != .string) return error.InvalidJson;
}
