const std = @import("std");
const uuid = @import("uuid.zig");
const Identity = @import("identity.zig").Identity;
pub const Entry = struct { identity: Identity, hash: [32]u8 };
pub const WireEntry = struct { receipt: @import("../protocol/response.zig").Receipt, hash: [32]u8 };
const Expiry = struct { at: u64, id: uuid.Uuid };
const Heap = std.PriorityQueue(Expiry, void, less);
pub const Ledger = struct {
    entries: std.AutoHashMapUnmanaged(uuid.Uuid, Entry) = .empty,
    expiry: Heap = .empty,
    maximum: usize = 1_000_000,
    pub const reserve = implReserve;
    pub const insert = implInsert;
    pub const expire = implExpire;
    pub const deinit = destroy;
    pub const restore = implRestore;
};

fn less(_: void, left: Expiry, right: Expiry) std.math.Order {
    return std.math.order(left.at, right.at);
}

fn implReserve(self: *Ledger, a: std.mem.Allocator) !void {
    if (self.entries.count() >= self.maximum) return error.ReceiptCapacity;
    try self.entries.ensureUnusedCapacity(a, 1);
    try self.expiry.ensureUnusedCapacity(a, 1);
}

fn implInsert(self: *Ledger, a: std.mem.Allocator, entry: Entry) void {
    self.entries.putAssumeCapacity(entry.identity.operation, entry);
    self.expiry.push(a, .{ .at = uuid.issued(entry.identity.operation) + 604_800_000_000, .id = entry.identity.operation }) catch unreachable; // reserved
}

fn implExpire(self: *Ledger, now_us: u64) void {
    while (self.expiry.peek()) |first| {
        if (first.at >= now_us) return;
        _ = self.expiry.pop();
        _ = self.entries.remove(first.id);
    }
}

fn destroy(self: *Ledger, a: std.mem.Allocator) void {
    self.entries.deinit(a);
    self.expiry.deinit(a);
}

fn implRestore(self: *Ledger, a: std.mem.Allocator, entry: Entry, now_us: u64) !void {
    if (uuid.issued(entry.identity.operation) + 604_800_000_000 < now_us) return;
    if (self.entries.contains(entry.identity.operation)) return error.CorruptStorage;
    try implReserve(self, a);
    implInsert(self, a, entry);
}
