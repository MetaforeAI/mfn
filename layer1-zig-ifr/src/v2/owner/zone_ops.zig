//! Private three-tier storage zoning verbs: internal.zone.{demote,promote,stats}.
const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Request = @import("../protocol/request.zig").Request;
const response = @import("../protocol/response.zig");
const proto = @import("../protocol/zone.zig");
const json = @import("../protocol/json.zig");
const output = @import("../protocol/output.zig");
const values = @import("values.zig");
const effect = @import("effect.zig");
const receipt_mod = @import("zone_receipt.zig");
const internal = @import("internal.zig");
const Identity = @import("../storage/identity.zig").Identity;
const uuid = @import("../storage/uuid.zig");
const record = @import("../record.zig");
const zone = @import("../store/zone.zig");
const tz = @import("../store/transaction_zone.zig");
const Pool = @import("../store/pool.zig").Pool;
const time = @import("../../platform/time.zig");

const DemoteOutcome = struct {
    identity: Identity,
    duplicate: bool,
    demoted: []const []const u8 = &.{},
    skipped_pinned: []const []const u8 = &.{},
    skipped_absent: []const []const u8 = &.{},
    unlink_ids: []const u64 = &.{},
    counts: proto.ZoneCounts = .{ .hot = 0, .warm = 0, .cold_stub = 0 },
};

const PromoteOutcome = struct {
    identity: Identity,
    duplicate: bool,
    promoted: []const []const u8 = &.{},
    skipped_absent: []const []const u8 = &.{},
    unlink_ids: []const u64 = &.{},
    counts: proto.ZoneCounts = .{ .hot = 0, .warm = 0, .cold_stub = 0 },
};

const Finalized = struct {
    status: response.Status,
    receipts: []const response.Receipt,
    failed: ?response.Response = null,
};

pub fn execute(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !?response.Response {
    if (std.mem.eql(u8, req.envelope.operation, "internal.zone.stats")) return try zoneStats(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.zone.demote")) return try zoneDemote(self, req, a, deadline);
    if (std.mem.eql(u8, req.envelope.operation, "internal.zone.promote")) return try zonePromote(self, req, a, deadline);
    return null;
}

fn zoneStats(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const pool = self.registry.pools.get(req.envelope.pool_id.?) orelse return error.PoolNotFound;
    const result = try values.owned(a, zone.poolStats(pool));
    return .{ .request_id = req.envelope.request_id, .status = .ok, .result = result };
}

fn zoneDemote(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try json.typed(proto.DemoteRequest, a, req.envelope.payload);
    try input.validate();
    const pool_id = req.envelope.pool_id.?;
    var outcome = try admitDemote(self, req, pool_id, input, a, deadline);
    const fin = try finalizeMutation(self, req, outcome.identity, a, deadline);
    if (fin.failed) |fail| return fail;
    if (fin.status == .committed and input.target_zone == .cold) unlinkWarmIds(self, pool_id, outcome.unlink_ids);
    if (outcome.duplicate) try fillDuplicateDemote(self, pool_id, input, &outcome, a, deadline);
    const result = try values.owned(a, .{
        .demoted = outcome.demoted,
        .skipped_pinned = outcome.skipped_pinned,
        .skipped_absent = outcome.skipped_absent,
        .zone_counts = outcome.counts,
    });
    return .{ .request_id = req.envelope.request_id, .status = fin.status, .receipts = fin.receipts, .result = result };
}

fn admitDemote(self: *Engine, req: Request, pool_id: []const u8, input: proto.DemoteRequest, a: std.mem.Allocator, deadline: i128) !DemoteOutcome {
    const operation = try uuid.parse(req.envelope.operation_id.?, true);
    const receipts: []const proto.ZoneReceipt = input.receipts orelse &.{};
    const min_rep: u8 = input.min_cold_replicas orelse 1;
    const hash = try internal.hash(a, .{
        .operation = @as([]const u8, "internal.zone.demote"),
        .pool_id = pool_id,
        .payload = .{
            .target_zone = input.target_zone,
            .memory_ids = input.memory_ids,
            .receipts = receipts,
            .min_cold_replicas = min_rep,
        },
    });
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    try checkOpen(self, deadline);
    const prepared = try self.journal.probe(operation, hash, deadline);
    if (prepared.duplicate) return .{ .identity = prepared.identity, .duplicate = true };
    return try executeDemoteTx(self, pool_id, input, prepared.identity, hash, a, deadline);
}

fn executeDemoteTx(self: *Engine, pool_id: []const u8, input: proto.DemoteRequest, identity: Identity, hash: [32]u8, a: std.mem.Allocator, deadline: i128) !DemoteOutcome {
    var tx = try self.registry.begin(deadline);
    defer tx.deinit();
    try time.check(deadline);
    const pool = self.registry.pools.get(pool_id) orelse return error.PoolNotFound;
    var acc: DemoteAccum = .{};
    const now_us = time.micros();
    for (input.memory_ids) |mem_id| {
        if (input.target_zone == .warm) {
            try classifyWarm(self, pool, mem_id, &acc, a);
        } else {
            try classifyCold(pool, mem_id, input, &acc, a);
        }
    }
    try tx.prepareZoneDemote(pool_id, input.target_zone, now_us, acc.specs.items);
    const item: effect.Effect = .{ .zone_demote = .{
        .pool_id = pool_id,
        .target_zone = input.target_zone,
        .demoted_at_us = now_us,
        .entries = acc.entries.items,
    } };
    try internal.commit(self, identity, hash, item, &tx, a, deadline);
    return .{
        .identity = identity,
        .duplicate = false,
        .demoted = acc.demoted.items,
        .skipped_pinned = acc.skipped_pinned.items,
        .skipped_absent = acc.skipped_absent.items,
        .unlink_ids = acc.unlink_ids.items,
        .counts = pool.zone.counts(pool.records.count()),
    };
}

const DemoteAccum = struct {
    demoted: std.ArrayList([]const u8) = .empty,
    skipped_pinned: std.ArrayList([]const u8) = .empty,
    skipped_absent: std.ArrayList([]const u8) = .empty,
    entries: std.ArrayList(effect.ZoneDemoteEntry) = .empty,
    specs: std.ArrayList(tz.DemoteSpec) = .empty,
    unlink_ids: std.ArrayList(u64) = .empty,
};

fn classifyWarm(self: *Engine, pool: *Pool, mem_id: []const u8, acc: *DemoteAccum, a: std.mem.Allocator) !void {
    const id = try record.positive(mem_id);
    if (pool.records.get(id)) |node| {
        if (node.record.memory.retention.pinned) return acc.skipped_pinned.append(a, mem_id);
        const digest = try receipt_mod.computePayloadDigest(a, pool.id, node.record);
        if (self.registry.data_dir) |dir| try zone.disk.writeWarmFile(dir, pool.id, id, digest.bytes);
        try acc.demoted.append(a, mem_id);
        try acc.entries.append(a, .{ .memory_id = mem_id, .payload_sha256 = try a.dupe(u8, &digest.hex), .stored_bytes = digest.bytes.len });
        try acc.specs.append(a, .{ .id = id, .payload_sha256 = digest.sha256, .stored_bytes = digest.bytes.len });
        return;
    }
    if (pool.zone.warm.get(id)) |meta| {
        if (meta.pinned) try acc.skipped_pinned.append(a, mem_id);
        return;
    }
    if (!pool.zone.cold.contains(id)) try acc.skipped_absent.append(a, mem_id);
}

fn classifyCold(pool: *Pool, mem_id: []const u8, input: proto.DemoteRequest, acc: *DemoteAccum, a: std.mem.Allocator) !void {
    const id = try record.positive(mem_id);
    const min_rep = input.min_cold_replicas orelse 1;
    const receipts = input.receipts orelse &.{};
    if (pool.zone.warm.get(id)) |meta| {
        if (meta.pinned) return acc.skipped_pinned.append(a, mem_id);
        const peers = verifyColdOrDefer(pool, mem_id, meta.payload_sha256, receipts, min_rep, a) catch |err| return err;
        const hex = try a.dupe(u8, &std.fmt.bytesToHex(meta.payload_sha256, .lower));
        try acc.demoted.append(a, mem_id);
        try acc.unlink_ids.append(a, id);
        try acc.entries.append(a, .{ .memory_id = mem_id, .payload_sha256 = hex, .stored_bytes = meta.warm_bytes, .cold_peers = peers });
        try acc.specs.append(a, .{ .id = id, .payload_sha256 = meta.payload_sha256, .stored_bytes = meta.warm_bytes, .cold_peers = peers });
        return;
    }
    if (pool.records.get(id)) |node| {
        if (node.record.memory.retention.pinned) return acc.skipped_pinned.append(a, mem_id);
        const digest = try receipt_mod.computePayloadDigest(a, pool.id, node.record);
        const peers = try verifyColdOrDefer(pool, mem_id, digest.sha256, receipts, min_rep, a);
        try acc.demoted.append(a, mem_id);
        try acc.entries.append(a, .{ .memory_id = mem_id, .payload_sha256 = try a.dupe(u8, &digest.hex), .stored_bytes = digest.bytes.len, .cold_peers = peers });
        try acc.specs.append(a, .{ .id = id, .payload_sha256 = digest.sha256, .stored_bytes = digest.bytes.len, .cold_peers = peers });
        return;
    }
    if (!pool.zone.cold.contains(id)) try acc.skipped_absent.append(a, mem_id);
}

fn verifyColdOrDefer(pool: *Pool, mem_id: []const u8, sha: [32]u8, receipts: []const proto.ZoneReceipt, min_rep: u8, a: std.mem.Allocator) ![]const []const u8 {
    return receipt_mod.verifyColdReceipts(a, pool.id, mem_id, sha, receipts, min_rep) catch |err| {
        if (err == error.UnverifiedColdOffload) pool.zone.cold_offload_deferred_count += 1;
        return err;
    };
}

fn fillDuplicateDemote(self: *Engine, pool_id: []const u8, input: proto.DemoteRequest, out: *DemoteOutcome, a: std.mem.Allocator, deadline: i128) !void {
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const pool = self.registry.pools.get(pool_id) orelse return;
    var demoted: std.ArrayList([]const u8) = .empty;
    var pinned: std.ArrayList([]const u8) = .empty;
    var absent: std.ArrayList([]const u8) = .empty;
    for (input.memory_ids) |mem_id| {
        const id = record.positive(mem_id) catch continue;
        try classifyDuplicateDemoteId(pool, id, mem_id, input.target_zone, &demoted, &pinned, &absent, a);
    }
    out.demoted = demoted.items;
    out.skipped_pinned = pinned.items;
    out.skipped_absent = absent.items;
    out.counts = pool.zone.counts(pool.records.count());
}

fn classifyDuplicateDemoteId(
    pool: *const Pool,
    id: u64,
    mem_id: []const u8,
    target: proto.TargetZone,
    demoted: *std.ArrayList([]const u8),
    pinned: *std.ArrayList([]const u8),
    absent: *std.ArrayList([]const u8),
    a: std.mem.Allocator,
) !void {
    if (pool.records.get(id)) |node| {
        if (node.record.memory.retention.pinned) try pinned.append(a, mem_id);
        return;
    }
    if (pool.zone.warm.get(id)) |meta| {
        if (meta.pinned) return pinned.append(a, mem_id);
        if (target == .warm) try demoted.append(a, mem_id);
        return;
    }
    if (pool.zone.cold.contains(id)) {
        if (target == .cold) try demoted.append(a, mem_id);
        return;
    }
    try absent.append(a, mem_id);
}

fn zonePromote(self: *Engine, req: Request, a: std.mem.Allocator, deadline: i128) !response.Response {
    const input = try json.typed(proto.PromoteRequest, a, req.envelope.payload);
    try input.validate();
    const pool_id = req.envelope.pool_id.?;
    var outcome = try admitPromote(self, req, pool_id, input, a, deadline);
    const fin = try finalizeMutation(self, req, outcome.identity, a, deadline);
    if (fin.failed) |fail| return fail;
    if (fin.status == .committed) unlinkWarmIds(self, pool_id, outcome.unlink_ids);
    if (outcome.duplicate) try fillDuplicatePromote(self, pool_id, input, &outcome, a, deadline);
    const result = try values.owned(a, .{
        .promoted = outcome.promoted,
        .skipped_absent = outcome.skipped_absent,
        .zone_counts = outcome.counts,
    });
    return .{ .request_id = req.envelope.request_id, .status = fin.status, .receipts = fin.receipts, .result = result };
}

fn admitPromote(self: *Engine, req: Request, pool_id: []const u8, input: proto.PromoteRequest, a: std.mem.Allocator, deadline: i128) !PromoteOutcome {
    const operation = try uuid.parse(req.envelope.operation_id.?, true);
    const restored: []const record.Canonical = input.restored_records orelse &.{};
    const hash = try internal.hash(a, .{
        .operation = @as([]const u8, "internal.zone.promote"),
        .pool_id = pool_id,
        .payload = .{
            .memory_ids = input.memory_ids,
            .restored_records = restored,
        },
    });
    try self.gate.lockUntil(deadline);
    defer self.gate.unlock();
    try checkOpen(self, deadline);
    const prepared = try self.journal.probe(operation, hash, deadline);
    if (prepared.duplicate) return .{ .identity = prepared.identity, .duplicate = true };
    return try executePromoteTx(self, pool_id, input, prepared.identity, hash, a, deadline);
}

const PromoteAccum = struct {
    promoted: std.ArrayList([]const u8) = .empty,
    skipped_absent: std.ArrayList([]const u8) = .empty,
    warm_ids: std.ArrayList([]const u8) = .empty,
    unlink_ids: std.ArrayList(u64) = .empty,
    restored: std.ArrayList(record.Canonical) = .empty,
    bodies: std.ArrayList([]const u8) = .empty,
};

fn executePromoteTx(self: *Engine, pool_id: []const u8, input: proto.PromoteRequest, identity: Identity, hash: [32]u8, a: std.mem.Allocator, deadline: i128) !PromoteOutcome {
    var tx = try self.registry.begin(deadline);
    defer tx.deinit();
    try time.check(deadline);
    const pool = self.registry.pools.get(pool_id) orelse return error.PoolNotFound;
    var acc: PromoteAccum = .{};
    const supplied = input.restored_records orelse &.{};
    for (input.memory_ids) |mem_id| try classifyPromote(self, pool, mem_id, supplied, &acc, a);
    try tx.prepareZonePromote(pool_id, acc.bodies.items);
    const item: effect.Effect = .{ .zone_promote = .{
        .pool_id = pool_id,
        .warm_ids = acc.warm_ids.items,
        .restored_records = acc.restored.items,
    } };
    try internal.commit(self, identity, hash, item, &tx, a, deadline);
    return .{
        .identity = identity,
        .duplicate = false,
        .promoted = acc.promoted.items,
        .skipped_absent = acc.skipped_absent.items,
        .unlink_ids = acc.unlink_ids.items,
        .counts = pool.zone.counts(pool.records.count()),
    };
}

fn classifyPromote(self: *Engine, pool: *const Pool, mem_id: []const u8, supplied: []const record.Canonical, acc: *PromoteAccum, a: std.mem.Allocator) !void {
    const id = try record.positive(mem_id);
    if (pool.records.contains(id)) return;
    if (pool.zone.warm.get(id)) |meta| {
        const dir = self.registry.data_dir orelse return error.CorruptStorage;
        const rec = try zone.disk.loadWarmRecord(a, dir, pool.id, id, meta.payload_sha256);
        try acc.bodies.append(a, try output.encode(a, rec, json.max_bytes));
        try acc.promoted.append(a, mem_id);
        try acc.warm_ids.append(a, mem_id);
        try acc.unlink_ids.append(a, id);
        return;
    }
    if (pool.zone.cold.get(id)) |stub| {
        const rec = findRestored(supplied, mem_id) orelse return error.ColdIntegrityMismatch;
        try verifyRestoredRecord(a, pool.id, stub.payload_sha256, rec);
        try acc.bodies.append(a, try output.encode(a, rec, json.max_bytes));
        try acc.promoted.append(a, mem_id);
        try acc.restored.append(a, rec);
        return;
    }
    try acc.skipped_absent.append(a, mem_id);
}

fn findRestored(items: []const record.Canonical, mem_id: []const u8) ?record.Canonical {
    for (items) |item| if (std.mem.eql(u8, item.memory.memory_id, mem_id)) return item;
    return null;
}

fn verifyRestoredRecord(a: std.mem.Allocator, pool_id: []const u8, expected_sha: [32]u8, rec: record.Canonical) !void {
    rec.validate() catch return error.ColdIntegrityMismatch;
    if (rec.provenance.layer != 1) return error.ColdIntegrityMismatch;
    const digest = receipt_mod.computePayloadDigest(a, pool_id, rec) catch return error.ColdIntegrityMismatch;
    if (!std.mem.eql(u8, &digest.sha256, &expected_sha)) return error.ColdIntegrityMismatch;
}

fn fillDuplicatePromote(self: *Engine, pool_id: []const u8, input: proto.PromoteRequest, out: *PromoteOutcome, a: std.mem.Allocator, deadline: i128) !void {
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const pool = self.registry.pools.get(pool_id) orelse return;
    var promoted: std.ArrayList([]const u8) = .empty;
    var absent: std.ArrayList([]const u8) = .empty;
    for (input.memory_ids) |mem_id| {
        const id = record.positive(mem_id) catch continue;
        if (pool.records.contains(id)) {
            try promoted.append(a, mem_id);
        } else if (!pool.zone.warm.contains(id) and !pool.zone.cold.contains(id)) {
            try absent.append(a, mem_id);
        }
    }
    out.promoted = promoted.items;
    out.skipped_absent = absent.items;
    out.counts = pool.zone.counts(pool.records.count());
}

fn finalizeMutation(self: *Engine, req: Request, identity: Identity, a: std.mem.Allocator, deadline: i128) !Finalized {
    if (req.envelope.durability != .accepted) {
        @import("../storage/control.zig").wait(self.journal, identity.sequence, deadline) catch {
            var failed = @import("failure.zig").response(req.envelope.request_id, error.DurabilityUnconfirmed);
            const receipts = try a.alloc(response.Receipt, 1);
            receipts[0] = try identity.wire(a, self.journal.status(identity));
            failed.receipts = receipts;
            return .{ .status = .@"error", .receipts = receipts, .failed = failed };
        };
    }
    const state = self.journal.status(identity);
    const receipts = try a.alloc(response.Receipt, 1);
    receipts[0] = try identity.wire(a, state);
    if (state == .failed) {
        var failed = @import("failure.zig").response(req.envelope.request_id, error.DurabilityFailed);
        failed.receipts = receipts;
        return .{ .status = .@"error", .receipts = receipts, .failed = failed };
    }
    return .{ .status = if (state == .committed) .committed else .accepted, .receipts = receipts };
}

fn unlinkWarmIds(self: *Engine, pool_id: []const u8, ids: []const u64) void {
    const dir = self.registry.data_dir orelse return;
    for (ids) |id| zone.disk.removeWarmFile(dir, pool_id, id);
}

fn checkOpen(self: *Engine, deadline: i128) !void {
    try self.lifecycle.lockUntil(deadline);
    const closing = self.closing;
    self.lifecycle.unlock();
    if (closing) return error.Closed;
}
