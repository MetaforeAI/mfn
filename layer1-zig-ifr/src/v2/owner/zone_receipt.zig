//! Cryptographic ZoneReceipt and canonical format-2 payload digest verification.
const std = @import("std");
const proto = @import("../protocol/zone.zig");
const payload = @import("../protocol/payload.zig");
const normalized = @import("../protocol/normalized.zig");
const intent = @import("../intent.zig");
const validation = @import("../validation.zig");
const record = @import("../record.zig");
const zone_disk = @import("../store/zone_disk.zig");

pub const PayloadDigest = struct {
    bytes: []u8,
    sha256: [32]u8,
    hex: [64]u8,
};

const ReceiptHashFields = struct {
    format_version: u8,
    pool_id: []const u8,
    pool_incarnation: []const u8,
    archive_node_id: []const u8,
    memory_id: []const u8,
    payload_sha256: []const u8,
    stored_bytes: u64,
    received_at_us: u64,
    expires_at_us: ?u64,
};

pub fn computePayloadDigest(a: std.mem.Allocator, pool_id: []const u8, rec: record.Canonical) !PayloadDigest {
    const encoded = try zone_disk.encodeCanonicalBody(a, pool_id, rec);
    return .{
        .bytes = encoded.bytes,
        .sha256 = encoded.sha256,
        .hex = std.fmt.bytesToHex(encoded.sha256, .lower),
    };
}

pub fn computeReceiptSha256(a: std.mem.Allocator, r: proto.ZoneReceipt) ![64]u8 {
    const val = try normalized.value(a, ReceiptHashFields{
        .format_version = r.format_version,
        .pool_id = r.pool_id,
        .pool_incarnation = r.pool_incarnation,
        .archive_node_id = r.archive_node_id,
        .memory_id = r.memory_id,
        .payload_sha256 = r.payload_sha256,
        .stored_bytes = r.stored_bytes,
        .received_at_us = r.received_at_us,
        .expires_at_us = r.expires_at_us,
    });
    const digest = try intent.hash(a, val);
    return std.fmt.bytesToHex(digest, .lower);
}

pub fn verifyReceipt(
    a: std.mem.Allocator,
    pool_id: []const u8,
    memory_id: []const u8,
    expected_payload_hex: []const u8,
    r: proto.ZoneReceipt,
) bool {
    if (r.format_version != 1) return false;
    if (!std.mem.eql(u8, r.pool_id, pool_id)) return false;
    if (!std.mem.eql(u8, r.memory_id, memory_id)) return false;
    if (r.stored_bytes == 0 or r.received_at_us == 0) return false;
    if (!payload.validOriginNodeId(r.archive_node_id)) return false;
    validation.identifier(r.pool_incarnation) catch return false;
    if (!proto.isLowerHex64(r.payload_sha256) or !proto.isLowerHex64(r.receipt_sha256)) return false;
    if (!std.mem.eql(u8, r.payload_sha256, expected_payload_hex)) return false;
    const expected_receipt = computeReceiptSha256(a, r) catch return false;
    return std.mem.eql(u8, r.receipt_sha256, &expected_receipt);
}

pub fn verifyColdReceipts(
    a: std.mem.Allocator,
    pool_id: []const u8,
    memory_id: []const u8,
    expected_sha256: [32]u8,
    receipts: []const proto.ZoneReceipt,
    min_cold_replicas: u8,
) ![]const []const u8 {
    const expected_hex = std.fmt.bytesToHex(expected_sha256, .lower);
    var peers: std.ArrayList([]const u8) = .empty;
    errdefer peers.deinit(a);
    for (receipts) |r| {
        if (!std.mem.eql(u8, r.memory_id, memory_id)) continue;
        if (!verifyReceipt(a, pool_id, memory_id, &expected_hex, r)) continue;
        if (containsPeer(peers.items, r.archive_node_id)) continue;
        if (peers.items.len < proto.max_cold_replicas) try peers.append(a, r.archive_node_id);
    }
    if (peers.items.len < min_cold_replicas) return error.UnverifiedColdOffload;
    std.sort.pdq([]const u8, peers.items, {}, peerLess);
    return peers.toOwnedSlice(a);
}

fn containsPeer(peers: []const []const u8, target: []const u8) bool {
    for (peers) |peer| if (std.mem.eql(u8, peer, target)) return true;
    return false;
}

fn peerLess(_: void, left: []const u8, right: []const u8) bool {
    return std.mem.order(u8, left, right) == .lt;
}
