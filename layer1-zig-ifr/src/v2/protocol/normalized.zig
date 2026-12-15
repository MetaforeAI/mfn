//! Typed -> Value preserves f32 promotion, unlike serialize/reparse of f32 text.
const std = @import("std");
const Allocator = std.mem.Allocator;
const Value = std.json.Value;
const request = @import("request.zig");
const payload = @import("payload.zig");

pub fn layerIntent(a: Allocator, req: request.Request) !Value {
    const normalized = switch (req.action) {
        .@"pool.put" => |pool| try value(a, payload.Descriptor{
            .vector_space = pool.vector_space orelse @import("../vectors.zig").default_space,
            .capacity = pool.capacity,
        }),
        inline else => |item| try value(a, item),
    };
    var fields: std.json.ObjectMap = .empty;
    try fields.put(a, "operation", .{ .string = req.envelope.operation });
    try fields.put(a, "pool_id", try value(a, req.envelope.pool_id));
    try fields.put(a, "payload", normalized);
    return .{ .object = fields };
}

pub fn value(a: Allocator, item: anytype) Allocator.Error!Value {
    const T = @TypeOf(item);
    if (T == std.json.ArrayHashMap([]const u8)) return stringMap(a, item);
    return switch (@typeInfo(T)) {
        .int => integer(a, item),
        .float => .{ .float = @as(f64, item) },
        .bool => .{ .bool = item },
        .@"enum" => .{ .string = @tagName(item) },
        .optional => if (item) |child| try value(a, child) else .null,
        .pointer => |info| if (info.child == u8) .{ .string = item } else try array(a, item),
        .array => try array(a, item),
        .@"struct" => try object(a, item),
        else => @compileError("unsupported normalized type " ++ @typeName(T)),
    };
}

fn integer(a: Allocator, item: anytype) !Value {
    return .{ .number_string = try std.fmt.allocPrint(a, "{d}", .{item}) };
}

fn array(a: Allocator, items: anytype) Allocator.Error!Value {
    var list: std.array_list.Managed(Value) = .init(a);
    for (items) |item| try list.append(try value(a, item));
    return .{ .array = list };
}

fn object(a: Allocator, item: anytype) Allocator.Error!Value {
    var result: std.json.ObjectMap = .empty;
    inline for (@typeInfo(@TypeOf(item)).@"struct".fields) |field| {
        if (comptime @TypeOf(item) == payload.Put and std.mem.eql(u8, field.name, "context_embedding")) {
            if (@field(item, field.name)) |ctx| try result.put(a, field.name, try value(a, ctx));
        } else {
            try result.put(a, field.name, try value(a, @field(item, field.name)));
        }
    }
    return .{ .object = result };
}

fn stringMap(a: Allocator, item: std.json.ArrayHashMap([]const u8)) !Value {
    var result: std.json.ObjectMap = .empty;
    for (item.map.keys(), item.map.values()) |key, text| try result.put(a, key, .{ .string = text });
    return .{ .object = result };
}
