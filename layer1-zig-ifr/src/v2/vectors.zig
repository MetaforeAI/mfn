const std = @import("std");
const Embedding = @import("record.zig").Embedding;
pub const Mode = enum { caller };
pub const Space = struct {
    id: []const u8,
    dimensions: usize,
    mode: Mode,
    pub const validate = validateSpace;
    pub const validateVector = implValidateVector;
};
pub const default_space: Space = .{ .id = "caller-patterns", .dimensions = 256, .mode = .caller };

fn validateSpace(space: Space) !void {
    try @import("validation.zig").identifier(space.id);
    if (space.dimensions == 0 or space.dimensions > 8192) return error.InvalidVector;
}

fn implValidateVector(space: Space, embedding: Embedding) !void {
    try validateSpace(space);
    if (!std.mem.eql(u8, space.id, embedding.space_id) or embedding.values.len != space.dimensions) return error.InvalidVector;
    _ = try norm(embedding.values);
}

pub fn norm(values: []const f32) !f64 {
    if (values.len == 0 or values.len > 8192) return error.InvalidVector;
    var squared: f64 = 0;
    for (values) |value| {
        if (!std.math.isFinite(value)) return error.InvalidVector;
        squared += @as(f64, value) * @as(f64, value);
    }
    if (squared <= 0 or !std.math.isFinite(squared)) return error.InvalidVector;
    return @sqrt(squared);
}
