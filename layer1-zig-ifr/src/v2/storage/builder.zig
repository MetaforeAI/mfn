const std = @import("std");
const db = @import("lmdb.zig");
const io = @import("io.zig");
const m = @import("manifest.zig");
const view = @import("view.zig");
const json = @import("../protocol/json.zig");
const effect = @import("../owner/effect.zig");
const Batch = struct {
    allocator: std.mem.Allocator,
    env: *const db.Env,
    tx: db.Transaction,
    rows: usize = 0,
    bytes: usize = 0,
    cutoff: u64,
    boundary: view.Boundary,
    deadline: i128,
    cancel: *const std.atomic.Value(bool),
    pub const event = applyEvent;
};
const Canonical = struct {
    batch: *Batch,
    source_boundary: view.Boundary,
    pub const row = copyCanonical;
};
const Receipts = struct {
    batch: *Batch,
    source_boundary: view.Boundary,
    pub const row = copyReceipt;
};

pub fn build(journal: *@import("journal.zig").Journal, source: view.View, deadline: i128) !m.Snapshot {
    const a = journal.allocator;
    const cutoff = @import("../../platform/time.zig").micros();
    const body = source.root.value.body;
    const id = @import("uuid.zig").text(try @import("uuid.zig").random());
    var name_buffer: [80]u8 = undefined;
    const name = try std.fmt.bufPrint(&name_buffer, "checkpoint-{s}.mdb", .{id});
    const boundary: view.Boundary = .{ .store_generation = body.store_generation, .sequence = body.active_starting_sequence - 1 };
    try construct(journal, name, source, boundary, cutoff, deadline);
    errdefer @import("candidate.zig").remove(journal.disk.dir, name);
    const descriptor = try @import("files.zig").descriptorUnless(journal.disk.dir, name, &journal.cancel_checkpoints);
    const owned_id = try a.dupe(u8, &id);
    errdefer a.free(owned_id);
    return .{ .checkpoint_id = owned_id, .created_at_us = cutoff, .receipt_cutoff_us = cutoff, .covered_sequence = boundary.sequence, .file = .{ .path = try a.dupe(u8, name), .bytes = descriptor.bytes, .sha256 = descriptor.sha256 } };
}

pub fn freeSnapshot(a: std.mem.Allocator, snapshot: m.Snapshot) void {
    a.free(snapshot.checkpoint_id);
    a.free(snapshot.file.path);
}

fn construct(journal: *@import("journal.zig").Journal, name: []const u8, source: view.View, boundary: view.Boundary, cutoff: u64, deadline: i128) !void {
    const dir = journal.disk.dir;
    const a = journal.allocator;
    var lock_buffer: [90]u8 = undefined;
    const lock_name = try std.fmt.bufPrint(&lock_buffer, "{s}-lock", .{name});
    if (try dir.exists(lock_name)) return error.AlreadyExists;
    const fd = try dir.file(name, true);
    _ = io.c.close(fd);
    errdefer {
        @import("candidate.zig").remove(dir, name);
        @import("candidate.zig").remove(dir, lock_name);
    }
    var path_buffer: [128]u8 = undefined;
    const path = try std.fmt.bufPrintZ(&path_buffer, "/proc/self/fd/{d}/{s}", .{ dir.fd, name });
    const env = try db.open(path, false);
    {
        defer env.close();
        var batch: Batch = .{ .allocator = a, .env = &env, .tx = try db.Transaction.begin(&env, false), .boundary = boundary, .cutoff = cutoff, .deadline = deadline, .cancel = &journal.cancel_checkpoints };
        defer batch.tx.abort();
        const metadata = try @import("../protocol/output.zig").encode(a, @import("reader.zig").Metadata{ .boundary = boundary, .receipt_cutoff_us = cutoff }, 4096);
        defer a.free(metadata);
        try batch.tx.put(env.metadata, "boundary", metadata, false);
        try copyPrevious(source, &batch);
        _ = try source.replay(false, &batch);
        try batch.tx.commit();
        try db.check(db.c.mdb_env_sync(env.ptr, 1));
    }
    try @import("directory.zig").remove(dir, lock_name);
    try dir.sync();
}

/// After every row: the deadline, and the owner closing (`error.Closed`), are checked here.
fn account(self: *Batch, bytes: usize) !void {
    try @import("../../platform/time.zig").check(self.deadline);
    if (self.cancel.load(.acquire)) return error.Closed;
    self.rows += 1;
    self.bytes += bytes;
    if (self.rows < 128 and self.bytes < 1024 * 1024) return;
    try self.tx.commit();
    self.tx = try db.Transaction.begin(self.env, false);
    self.rows = 0;
    self.bytes = 0;
}

fn copyPrevious(source: view.View, batch: *Batch) !void {
    const previous = source.root.value.body.snapshot orelse return;
    const reader = try @import("reader.zig").Reader.open(batch.allocator, source);
    defer reader.close();
    var tx = try db.Transaction.begin(&reader.env, true);
    defer tx.abort();
    const boundary: view.Boundary = .{ .store_generation = source.root.value.body.store_generation, .sequence = previous.covered_sequence };
    try tx.rows(reader.env.canonical, Canonical{ .batch = batch, .source_boundary = boundary });
    try tx.rows(reader.env.receipts, Receipts{ .batch = batch, .source_boundary = boundary });
}

fn copyCanonical(self: Canonical, key: []const u8, bytes: []const u8) !void {
    var arena = std.heap.ArenaAllocator.init(self.batch.allocator);
    defer arena.deinit();
    const item = try effect.decodeRow(arena.allocator(), bytes);
    try effect.validateOrigin(item, try @import("uuid.zig").parse(self.source_boundary.store_generation, false), self.source_boundary.sequence, null);
    var buffer: [256]u8 = undefined;
    if (!std.mem.eql(u8, key, try effect.key(&buffer, item))) return error.CorruptStorage;
    try self.batch.tx.put(self.batch.env.canonical, key, bytes, false);
    try account(self.batch, key.len + bytes.len);
}

fn copyReceipt(self: Receipts, key: []const u8, bytes: []const u8) !void {
    const parsed = try json.parse(self.batch.allocator, bytes);
    defer parsed.deinit();
    const item = try json.typed(@import("ledger.zig").WireEntry, parsed.arena.allocator(), parsed.value);
    const identity = try @import("identity.zig").Identity.from(item.receipt);
    if (item.receipt.state != .committed or identity.sequence > self.source_boundary.sequence or !std.mem.eql(u8, key, &@import("uuid.zig").text(identity.operation)) or !std.mem.eql(u8, item.receipt.store_generation, self.source_boundary.store_generation)) return error.CorruptStorage;
    if (@import("uuid.zig").issued(identity.operation) + 604_800_000_000 >= self.batch.cutoff) try self.batch.tx.put(self.batch.env.receipts, key, bytes, true);
    try account(self.batch, key.len + bytes.len);
}

fn applyEvent(self: *Batch, event: @import("wal.zig").Event, attachment: []const u8) !void {
    var arena = std.heap.ArenaAllocator.init(self.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const item = try effect.decode(a, event.payload, attachment);
    const identity = try @import("identity.zig").Identity.from(event.receipt);
    try effect.validateOrigin(item, try @import("uuid.zig").parse(self.boundary.store_generation, false), identity.sequence, identity);
    const written = try @import("../owner/apply.zig").checkpoint(&self.tx, item, self.allocator);
    try account(self, written);
    if (@import("uuid.zig").issued(identity.operation) + 604_800_000_000 >= self.cutoff) {
        const entry: @import("ledger.zig").WireEntry = .{ .receipt = try identity.wire(a, .committed), .hash = event.intent_hash };
        const bytes = try @import("../protocol/output.zig").encode(a, entry, 4096);
        try self.tx.put(self.env.receipts, &@import("uuid.zig").text(identity.operation), bytes, true);
        try account(self, bytes.len + 36);
    }
}
