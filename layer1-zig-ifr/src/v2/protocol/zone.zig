//! Strict UID-private three-tier storage zoning DTOs and envelope sanitization.
const std = @import("std");
const json = @import("json.zig");
const payload = @import("payload.zig");
const record = @import("../record.zig");

pub const max_demote_ids: usize = 256;
pub const max_promote_ids: usize = 64;
pub const max_cold_replicas: u8 = 8;
pub const max_receipts: usize = max_demote_ids * max_cold_replicas;

pub const TargetZone = enum { warm, cold };

pub const ZoneReceipt = struct {
    format_version: u8,
    pool_id: []const u8,
    pool_incarnation: []const u8,
    archive_node_id: []const u8,
    memory_id: []const u8,
    payload_sha256: []const u8,
    stored_bytes: u64,
    received_at_us: u64,
    expires_at_us: ?u64,
    receipt_sha256: []const u8,
};

pub const DemoteRequest = struct {
    target_zone: TargetZone,
    memory_ids: []const []const u8,
    receipts: ?[]const ZoneReceipt = null,
    min_cold_replicas: ?u8 = null,

    pub fn validate(self: DemoteRequest) !void {
        try validateIdList(self.memory_ids, max_demote_ids);
        const min_rep = self.min_cold_replicas orelse 1;
        if (min_rep == 0 or min_rep > max_cold_replicas) return error.InvalidPayload;
        if (self.receipts) |items| if (items.len > max_receipts) return error.InvalidPayload;
    }
};

pub const PromoteRequest = struct {
    memory_ids: []const []const u8,
    restored_records: ?[]const record.Canonical = null,

    pub fn validate(self: PromoteRequest) !void {
        try validateIdList(self.memory_ids, max_promote_ids);
        if (self.restored_records) |items| {
            if (items.len > max_promote_ids) return error.InvalidPayload;
            for (items) |item| _ = try record.positive(item.memory.memory_id);
        }
    }
};

pub const ZoneCounts = struct { hot: u64, warm: u64, cold_stub: u64 };

pub const ZoneStats = struct {
    hot_count: u64,
    warm_count: u64,
    cold_stub_count: u64,
    pinned_count: u64,
    hot_bytes: u64,
    warm_bytes: u64,
    oldest_hot_us: ?u64,
    oldest_warm_us: ?u64,
    last_demote_us: ?u64,
    cold_offload_deferred_count: u64,
};

pub fn isLowerHex64(text: []const u8) bool {
    if (text.len != 64) return false;
    for (text) |byte| {
        const digit = byte >= '0' and byte <= '9';
        const lower = byte >= 'a' and byte <= 'f';
        if (!digit and !lower) return false;
    }
    return true;
}

pub fn validWindow(since_us: ?u64, until_us: ?u64) !void {
    if (since_us != null and until_us != null and since_us.? > until_us.?) {
        return error.InvalidSearch;
    }
}

fn validateIdList(ids: []const []const u8, max_len: usize) !void {
    if (ids.len == 0 or ids.len > max_len) return error.InvalidPayload;
    var seen: [max_demote_ids]u64 = undefined;
    for (ids, 0..) |raw, idx| {
        const id = try record.positive(raw);
        if (containsId(seen[0..idx], id)) return error.InvalidPayload;
        seen[idx] = id;
    }
}

fn containsId(ids: []const u64, target: u64) bool {
    for (ids) |id| if (id == target) return true;
    return false;
}

pub fn sanitize(a: std.mem.Allocator, source: anytype) !?@TypeOf(source) {
    var result = source;
    if (std.mem.eql(u8, source.operation, "internal.zone.stats")) {
        _ = try json.typed(payload.Empty, a, source.payload);
        result.operation = "pool.get";
        result.payload = .{ .object = .{} };
        return result;
    }
    if (std.mem.eql(u8, source.operation, "internal.zone.demote")) {
        try (try json.typed(DemoteRequest, a, source.payload)).validate();
        return try sanitizeMutation(a, source);
    }
    if (std.mem.eql(u8, source.operation, "internal.zone.promote")) {
        try (try json.typed(PromoteRequest, a, source.payload)).validate();
        return try sanitizeMutation(a, source);
    }
    return null;
}

fn sanitizeMutation(a: std.mem.Allocator, source: anytype) !@TypeOf(source) {
    var result = source;
    result.operation = "memory.delete";
    var object: std.json.ObjectMap = .{};
    try object.put(a, "memory_id", .{ .string = "1" });
    result.payload = .{ .object = object };
    return result;
}
