//! Unpublished state validates every committed source before active-tail truncation.
const std = @import("std");
const Journal = @import("../storage/journal.zig").Journal;
const Registry = @import("../store/state.zig").Registry;
const view = @import("../storage/view.zig");
const json = @import("../protocol/json.zig");
const effect = @import("effect.zig");
const Identity = @import("../storage/identity.zig").Identity;
pub const Recovered = struct { journal: *Journal, registry: *Registry };
const Consumer = struct {
    journal: *Journal,
    registry: *Registry,
    now_us: u64,
    pub const event = consumeEvent;
};
const Canonical = struct {
    consumer: *Consumer,
    boundary: view.Boundary,
    pub const row = canonical;
};
const Receipts = struct {
    consumer: *Consumer,
    boundary: view.Boundary,
    pub const row = receipt;
};

pub fn open(a: std.mem.Allocator, path: []const u8) !Recovered {
    var disk = try @import("../storage/disk.zig").Disk.open(a, path);
    errdefer disk.close();
    const journal = try a.create(Journal);
    errdefer a.destroy(journal);
    journal.* = .{ .allocator = a, .disk = disk, .next_sequence = 1, .epoch = try @import("../storage/uuid.zig").random() };
    errdefer journal.ledger.deinit(a);
    const registry = try Registry.create(a, @import("../store/budget.zig").maximum_bytes);
    errdefer registry.deinit();
    registry.data_dir = try @import("../storage/io.zig").Dir.open(path);
    const source = try view.View.open(a, disk.dir, disk.root.value.body);
    defer source.close();
    var consumer: Consumer = .{ .journal = journal, .registry = registry, .now_us = @import("../../platform/time.zig").micros() };
    try previous(source, &consumer);
    const report = try source.replay(true, &consumer);
    try @import("../storage/pins.zig").validateAll(journal);
    try @import("../storage/orphans.zig").reclaim(a, journal.disk.dir, journal.disk.root.value.body);
    try @import("../storage/disk.zig").prepareAppend(&journal.disk, report.sequence, report.end);
    journal.next_sequence = try std.math.add(u64, report.sequence, 1);
    journal.committed.store(report.sequence, .release);
    var unsnapped: u64 = report.end -| 24;
    for (disk.root.value.body.sealed_segments) |segment| unsnapped += segment.file.bytes -| 24;
    journal.disk.unsnapshotted_bytes.store(unsnapped, .release);
    return .{ .journal = journal, .registry = registry };
}

fn previous(source: view.View, consumer: *Consumer) !void {
    const snapshot = source.root.value.body.snapshot orelse return;
    const reader = try @import("../storage/reader.zig").Reader.open(consumer.journal.allocator, source);
    defer reader.close();
    var tx = try @import("../storage/lmdb.zig").Transaction.begin(&reader.env, true);
    defer tx.abort();
    const boundary: view.Boundary = .{ .store_generation = source.root.value.body.store_generation, .sequence = snapshot.covered_sequence };
    try tx.rows(reader.env.canonical, Canonical{ .consumer = consumer, .boundary = boundary });
    try tx.rows(reader.env.receipts, Receipts{ .consumer = consumer, .boundary = boundary });
}

fn canonical(self: Canonical, key: []const u8, value: []const u8) !void {
    var arena = std.heap.ArenaAllocator.init(self.consumer.journal.allocator);
    defer arena.deinit();
    const item = try effect.decodeRow(arena.allocator(), value);
    try effect.validateOrigin(item, self.consumer.journal.disk.generation, self.boundary.sequence, null);
    var buffer: [256]u8 = undefined;
    if (!std.mem.eql(u8, key, try effect.key(&buffer, item))) return error.CorruptStorage;
    try apply(self.consumer, item);
}

fn receipt(self: Receipts, key: []const u8, value: []const u8) !void {
    const a = self.consumer.journal.allocator;
    const parsed = try json.parse(a, value);
    defer parsed.deinit();
    const entry = try json.typed(@import("../storage/ledger.zig").WireEntry, parsed.arena.allocator(), parsed.value);
    const identity = try Identity.from(entry.receipt);
    if (entry.receipt.state != .committed or identity.sequence > self.boundary.sequence or !std.mem.eql(u8, &identity.generation, &self.consumer.journal.disk.generation) or !std.mem.eql(u8, key, &@import("../storage/uuid.zig").text(identity.operation))) return error.CorruptStorage;
    try self.consumer.journal.ledger.restore(a, .{ .identity = identity, .hash = entry.hash }, self.consumer.now_us);
}

fn consumeEvent(self: *Consumer, event: @import("../storage/wal.zig").Event, attachment: []const u8) !void {
    const a = self.journal.allocator;
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const item = try effect.decode(arena.allocator(), event.payload, attachment);
    const identity = try Identity.from(event.receipt);
    try effect.validateOrigin(item, self.journal.disk.generation, identity.sequence, identity);
    try self.journal.ledger.restore(a, .{ .identity = identity, .hash = event.intent_hash }, self.now_us);
    try apply(self, item);
}

fn apply(self: *Consumer, item: effect.Effect) !void {
    var tx = try self.registry.begin(std.math.maxInt(i128));
    defer tx.deinit();
    try @import("apply.zig").prepare(&tx, item, self.journal.allocator);
    tx.apply();
    cleanupReplayedWarmFiles(self.registry, item);
}

fn cleanupReplayedWarmFiles(registry: *Registry, item: effect.Effect) void {
    const dir = registry.data_dir orelse return;
    switch (item) {
        .zone_demote => |z| if (z.target_zone == .cold) {
            for (z.entries) |entry| removeWarmId(dir, z.pool_id, entry.memory_id);
        },
        .zone_promote => |z| for (z.warm_ids) |mid| removeWarmId(dir, z.pool_id, mid),
        .zone_cold => |c| removeWarmId(dir, c.pool_id, c.memory_id),
        else => {},
    }
}

fn removeWarmId(dir: @import("../storage/io.zig").Dir, pool_id: []const u8, mem_id: []const u8) void {
    const id = @import("../record.zig").positive(mem_id) catch return;
    @import("../store/zone_disk.zig").removeWarmFile(dir, pool_id, id);
}
