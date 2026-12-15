//! Only actual layer-1 capabilities decode; unknown/foreign operations reject.
const std = @import("std");
const json = @import("json.zig");
const p = @import("payload.zig");
const valid = @import("../validation.zig");
const record = @import("../record.zig");
pub const Action = union(enum) {
    ping: p.Empty,
    @"health.get": p.Empty,
    @"stats.get": p.Empty,
    @"pool.put": p.Pool,
    @"pool.get": p.Empty,
    @"pool.list": p.Page,
    @"pool.delete": p.Empty,
    @"memory.put": p.Put,
    @"experience.put": p.ExperiencePut,
    @"memory.delete": p.Ref,
    @"memory.peek": p.Ref,
    @"operation.get": p.Operation,
    @"admin.pause_writes": p.Empty,
    @"admin.resume_writes": p.Empty,
    @"admin.flush": p.Empty,
    @"admin.snapshot": p.Empty,
    @"admin.checkpoint.pin": p.Lease,
    @"admin.checkpoint.release": p.Lease,
};
pub const Tag = std.meta.Tag(Action);

pub fn decode(a: std.mem.Allocator, tag: Tag, value: std.json.Value) !Action {
    const result: Action = switch (tag) {
        inline else => |selected| @unionInit(Action, @tagName(selected), try json.typed(@FieldType(Action, @tagName(selected)), a, value)),
    };
    try validate(result);
    return result;
}

pub fn validate(value: Action) !void {
    switch (value) {
        .@"pool.put" => |item| try item.validate(),
        .@"memory.put" => |item| try item.validate(),
        .@"experience.put" => |item| try item.validate(),
        .@"memory.delete", .@"memory.peek" => |item| _ = try record.positive(item.memory_id),
        .@"operation.get" => |item| try record.uuid(item.operation_id, true),
        .@"admin.checkpoint.pin", .@"admin.checkpoint.release" => |item| try record.uuid(item.lease_id, false),
        .@"pool.list" => |item| {
            try valid.topK(item.top_k);
            if (item.after) |after| try valid.identifier(after);
        },
        else => {},
    }
}

pub fn mutation(tag: Tag) bool {
    return switch (tag) {
        .@"pool.put", .@"pool.delete", .@"memory.put", .@"experience.put", .@"memory.delete" => true,
        else => false,
    };
}

pub fn pooled(tag: Tag) bool {
    return switch (tag) {
        .@"pool.put", .@"pool.get", .@"pool.delete", .@"memory.put", .@"experience.put", .@"memory.delete", .@"memory.peek" => true,
        else => false,
    };
}
