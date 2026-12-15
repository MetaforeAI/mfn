const std = @import("std");
const uuid = @import("uuid.zig");
const model = @import("../record.zig");
pub const Identity = struct {
    generation: uuid.Uuid,
    epoch: uuid.Uuid,
    operation: uuid.Uuid,
    sequence: u64,
    pub const wire = implWire;
    pub const origin = implOrigin;
    pub const from = implFrom;
};

fn implOrigin(self: Identity, a: std.mem.Allocator) !model.ReceiptIdentity {
    return .{
        .store_generation = try a.dupe(u8, &uuid.text(self.generation)),
        .writer_epoch = try a.dupe(u8, &uuid.text(self.epoch)),
        .operation_id = try a.dupe(u8, &uuid.text(self.operation)),
        .sequence = self.sequence,
    };
}

fn implWire(self: Identity, a: std.mem.Allocator, state: model.ReceiptState) !@import("../protocol/response.zig").Receipt {
    const fields = try implOrigin(self, a);
    return .{ .store_generation = fields.store_generation, .writer_epoch = fields.writer_epoch, .operation_id = fields.operation_id, .sequence = fields.sequence, .state = state };
}

fn implFrom(item: anytype) !Identity {
    if (item.sequence == 0) return error.CorruptStorage;
    return .{ .generation = try uuid.parse(item.store_generation, false), .epoch = try uuid.parse(item.writer_epoch, false), .operation = try uuid.parse(item.operation_id, true), .sequence = item.sequence };
}

pub fn equal(left: Identity, right: Identity) bool {
    return left.sequence == right.sequence and std.mem.eql(u8, &left.generation, &right.generation) and
        std.mem.eql(u8, &left.epoch, &right.epoch) and std.mem.eql(u8, &left.operation, &right.operation);
}
