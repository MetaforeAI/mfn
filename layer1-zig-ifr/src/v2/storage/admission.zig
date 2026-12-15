const std = @import("std");
const j = @import("journal.zig");
const uuid = @import("uuid.zig");
const Identity = @import("identity.zig").Identity;
pub const Probe = struct { identity: Identity, duplicate: bool };

pub fn probe(self: *j.Journal, operation: uuid.Uuid, hash: [32]u8, deadline: i128) !Probe {
    try uuid.validateAt(operation, @import("../../platform/time.zig").micros());
    try self.mutex.lockUntil(deadline);
    defer self.mutex.unlock();
    self.ledger.expire(@import("../../platform/time.zig").micros());
    if (self.ledger.entries.get(operation)) |entry| {
        if (!std.mem.eql(u8, &entry.hash, &hash)) return error.Conflict;
        return .{ .identity = entry.identity, .duplicate = true };
    }
    try j.healthy(self);
    if (self.paused) return error.AdmissionPaused;
    return .{ .identity = j.hint(self, operation), .duplicate = false };
}

pub fn admit(self: *j.Journal, expected: Identity, hash: [32]u8, frame: []u8, transaction: anytype, deadline: i128) !void {
    try self.mutex.lockUntil(deadline);
    defer self.mutex.unlock();
    try j.healthy(self);
    if (self.paused) return error.AdmissionPaused;
    if (!@import("identity.zig").equal(expected, j.hint(self, expected.operation))) return error.AdmissionChanged;
    try uuid.validateAt(expected.operation, @import("../../platform/time.zig").micros());
    if (self.ledger.entries.contains(expected.operation)) return error.AdmissionChanged;
    if (self.events >= 1024 or frame.len > 64 * 1024 * 1024 - self.bytes) return error.Overloaded;
    if (self.next_sequence == std.math.maxInt(u64)) return error.Capacity;
    try self.ledger.reserve(self.allocator);
    try @import("../../platform/time.zig").check(deadline);
    self.ledger.insert(self.allocator, .{ .identity = expected, .hash = hash });
    self.queue[(self.head + self.count) % self.queue.len] = .{ .frame = frame, .sequence = expected.sequence };
    self.count += 1;
    self.events += 1;
    self.bytes += frame.len;
    self.next_sequence += 1;
    transaction.apply(); // No fallible work or disk I/O after this reservation.
}
