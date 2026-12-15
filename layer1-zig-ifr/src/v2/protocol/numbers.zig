//! Zig's default JSON formatter emits -0; JSON consumers may parse that as int 0.
//! Preserve a floating negative zero explicitly, without another JSON tree/copy.
const std = @import("std");

pub fn write(s: *std.json.Stringify, number: anytype) !void {
    if (number == 0 and std.math.signbit(number)) return s.print("-0.0", .{});
    return s.write(number);
}

pub fn embedding(self: anytype, s: *std.json.Stringify) !void {
    try s.beginObject();
    try s.objectField("space_id");
    try s.write(self.space_id);
    try s.objectField("values");
    try s.beginArray();
    for (self.values) |number| try write(s, number);
    try s.endArray();
    try s.endObject();
}

pub fn attention(self: anytype, s: *std.json.Stringify) !void {
    try s.beginObject();
    try s.objectField("activation");
    try write(s, self.activation);
    try s.objectField("updated_at_us");
    try s.write(self.updated_at_us);
    try s.objectField("half_life_us");
    try s.write(self.half_life_us);
    try s.endObject();
}
