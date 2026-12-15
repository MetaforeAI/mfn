//! Deep copy of a typed record into one allocator, so the copy owns every byte it points to.
//!
//! std.json's value-based parse (`parseFromValueLeaky`) borrows strings from the parsed tree, so a
//! typed record could not outlive that tree. Copying it out lets the tree (every number a separate
//! allocation; about 130 KB for a 384-float embedding) be freed as soon as the record is validated.
const std = @import("std");
const Allocator = std.mem.Allocator;

pub fn deep(comptime T: type, a: Allocator, value: T) Allocator.Error!T {
    switch (@typeInfo(T)) {
        .int, .float, .bool, .@"enum" => return value,
        .optional => |info| return if (value) |inner| try deep(info.child, a, inner) else null,
        .pointer => |info| return try copySlice(info, a, value),
        .@"struct" => |info| {
            if (comptime isStringMap(T)) return try copyStringMap(T, a, value);
            var out: T = undefined;
            inline for (info.fields) |field| @field(out, field.name) = try deep(field.type, a, @field(value, field.name));
            return out;
        },
        else => @compileError("clone.deep: unsupported type " ++ @typeName(T)),
    }
}

fn copySlice(comptime info: std.builtin.Type.Pointer, a: Allocator, value: anytype) Allocator.Error![]const info.child {
    if (info.size != .slice) @compileError("clone.deep: only slices are supported");
    if (info.child == u8) return try a.dupe(u8, value);
    const out = try a.alloc(info.child, value.len);
    for (value, out) |item, *slot| slot.* = try deep(info.child, a, item);
    return out;
}

/// `std.json.ArrayHashMap(V)`: a struct whose only field is a `std.StringArrayHashMapUnmanaged(V)`.
fn isStringMap(comptime T: type) bool {
    return @typeInfo(T).@"struct".fields.len == 1 and @hasField(T, "map") and @hasDecl(T, "jsonParseFromValue");
}

fn copyStringMap(comptime T: type, a: Allocator, value: T) Allocator.Error!T {
    var out: T = .{};
    try out.map.ensureTotalCapacity(a, value.map.count());
    var entries = value.map.iterator();
    while (entries.next()) |entry| {
        const key = try a.dupe(u8, entry.key_ptr.*);
        out.map.putAssumeCapacity(key, try deep(@TypeOf(entry.value_ptr.*), a, entry.value_ptr.*));
    }
    return out;
}

const t = std.testing;
const Pair = struct { name: []const u8, values: []const f32, tags: []const []const u8, limit: ?u64, ratio: f64, on: bool };

test "deep copies slices, nested slices, optionals and scalars and shares no memory" {
    var source_arena = std.heap.ArenaAllocator.init(t.allocator);
    const original: Pair = .{
        .name = try source_arena.allocator().dupe(u8, "name"),
        .values = try source_arena.allocator().dupe(f32, &.{ 0.25, 0.5, 0.75 }),
        .tags = try source_arena.allocator().dupe([]const u8, &.{ "a", "bc" }),
        .limit = 7,
        .ratio = 1.5,
        .on = true,
    };
    var copy_arena = std.heap.ArenaAllocator.init(t.allocator);
    defer copy_arena.deinit();
    const copy = try deep(Pair, copy_arena.allocator(), original);
    source_arena.deinit(); // the copy must not point into the source
    try t.expectEqualStrings("name", copy.name);
    try t.expectEqualSlices(f32, &.{ 0.25, 0.5, 0.75 }, copy.values);
    try t.expectEqual(@as(usize, 2), copy.tags.len);
    try t.expectEqualStrings("bc", copy.tags[1]);
    try t.expectEqual(@as(?u64, 7), copy.limit);
    try t.expectEqual(@as(f64, 1.5), copy.ratio);
}

test "deep copies a string map and an absent optional" {
    const Map = std.json.ArrayHashMap([]const u8);
    const Holder = struct { metadata: Map, expires: ?u64 };
    var source_arena = std.heap.ArenaAllocator.init(t.allocator);
    var original: Holder = .{ .metadata = .{}, .expires = null };
    try original.metadata.map.put(source_arena.allocator(), try source_arena.allocator().dupe(u8, "k1"), try source_arena.allocator().dupe(u8, "v1"));
    try original.metadata.map.put(source_arena.allocator(), try source_arena.allocator().dupe(u8, "k2"), try source_arena.allocator().dupe(u8, "v2"));
    var copy_arena = std.heap.ArenaAllocator.init(t.allocator);
    defer copy_arena.deinit();
    const copy = try deep(Holder, copy_arena.allocator(), original);
    source_arena.deinit();
    try t.expectEqual(@as(usize, 2), copy.metadata.map.count());
    try t.expectEqualStrings("v2", copy.metadata.map.get("k2").?);
    try t.expectEqual(@as(?u64, null), copy.expires);
}

test "deep copy of a canonical record survives freeing the parsed tree" {
    const json = @import("json.zig");
    const record = @import("../record.zig");
    const support = @import("../store/test_support.zig");
    const body = try support.canonicalWith(t.allocator, 9, "clone me", 3, "fixture", &.{ 0.6, 0.8 });
    defer t.allocator.free(body);
    var copy_arena = std.heap.ArenaAllocator.init(t.allocator);
    defer copy_arena.deinit();
    const copy = blk: {
        const tree = try json.parse(t.allocator, body);
        defer tree.deinit();
        const parsed = try json.typed(record.Canonical, tree.arena.allocator(), tree.value);
        break :blk try deep(record.Canonical, copy_arena.allocator(), parsed);
    };
    try copy.validate();
    try t.expectEqualStrings("clone me", copy.memory.content);
    try t.expectEqualStrings("9", copy.memory.memory_id);
    try t.expectEqualSlices(f32, &.{ 0.6, 0.8 }, copy.memory.embedding.values);
    try t.expectEqualStrings("kept", copy.memory.tags[0]);
}
