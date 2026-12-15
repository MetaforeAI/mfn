//! Shared irreversible reservation path; caller holds the owner's mutation gate.
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Identity = @import("../storage/identity.zig").Identity;

pub fn hash(a: std.mem.Allocator, intent: anytype) ![32]u8 {
    return @import("../intent.zig").hash(a, try @import("../protocol/normalized.zig").value(a, intent));
}

pub fn commit(self: *Engine, identity: Identity, intent_hash: [32]u8, item: @import("effect.zig").Effect, tx: *@import("../store/transaction.zig").Transaction, a: std.mem.Allocator, deadline: i128) !void {
    try @import("effect.zig").validateOrigin(item, self.journal.disk.generation, identity.sequence, identity);
    const stored = try @import("effect.zig").encoded(a, item);
    defer stored.deinit(a);
    const payload = try @import("../protocol/json.zig").parse(a, stored.json);
    defer payload.deinit();
    const frame = try @import("../storage/wal.zig").encode(self.allocator, @import("../storage/wal.zig").Event{ .receipt = try identity.wire(a, .accepted), .intent_hash = intent_hash, .payload = payload.value }, stored.attachment);
    errdefer self.allocator.free(frame);
    try self.journal.admit(identity, intent_hash, frame, tx, deadline);
}
