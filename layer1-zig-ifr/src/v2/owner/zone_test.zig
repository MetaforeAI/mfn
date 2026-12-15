//! Phase 4A three-tier storage zoning (Hot / Warm / ColdStub) verification tests.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const json = @import("../protocol/json.zig");
const payload = @import("../protocol/payload.zig");
const proto = @import("../protocol/zone.zig");
const receipt_mod = @import("zone_receipt.zig");
const record = @import("../record.zig");
const io = @import("../storage/io.zig");
const time = @import("../../platform/time.zig");

const vec_a = [_]f32{ 1.0, 0.0 };
const vec_b = [_]f32{ 0.0, 1.0 };
const vec_c = [_]f32{ 0.8, 0.6 };
const vec_d = [_]f32{ 0.6, 0.8 };
const ctx_a = [_]f32{ 0.0, 1.0 };
const ctx_b = [_]f32{ 1.0, 0.0 };
const peer_1 = "archive-01-6ba7b810-9dad-11d1-80b4-00c04fd430c8";
const peer_2 = "archive-02-6ba7b810-9dad-11d1-80b4-00c04fd430c9";
const inc_uuid = "7c9e6679-7425-40de-944b-e07fc1f90ae7";

fn u64Field(obj: std.json.ObjectMap, name: []const u8, a: std.mem.Allocator) !u64 {
    return json.typed(u64, a, obj.get(name).?);
}

fn expectError(owner: *Engine, body: []const u8, code: []const u8, retryable: bool) !void {
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("error", reply.value.object.get("status").?.string);
    const err = reply.value.object.get("error").?.object;
    try t.expectEqualStrings(code, err.get("code").?.string);
    try t.expectEqual(retryable, err.get("retryable").?.bool);
}

fn putMem(owner: *Engine, id: []const u8, content: []const u8, vec: []const f32, ctx: ?[]const f32, pinned: bool) !void {
    const ctx_emb: ?record.Embedding = if (ctx) |v| .{ .space_id = "ctx-v1", .values = v } else null;
    const req = try s.request("memory.put", "a", .{
        .memory_id = id,
        .content = content,
        .embedding = record.Embedding{ .space_id = "caller", .values = vec },
        .context_embedding = ctx_emb,
        .tags = &[_][]const u8{"scope:alpha"},
        .retention = payload.Retention{ .pinned = pinned },
    }, &try s.id(), false);
    defer t.allocator.free(req);
    try s.committed(owner, req);
}

fn zoneStats(owner: *Engine) !std.json.Parsed(std.json.Value) {
    const req = try s.request("internal.zone.stats", "a", payload.Empty{}, null, false);
    defer t.allocator.free(req);
    const reply = try s.call(owner, req);
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    return reply;
}

fn warmFileExists(root: *const s.Root, id: []const u8) !bool {
    const layer = try s.layerPath(root);
    defer t.allocator.free(layer);
    const dir = try io.Dir.open(layer);
    defer dir.close();
    const warm = (try @import("../store/zone_disk.zig").openExistingChild(dir, "warm")) orelse return false;
    defer warm.close();
    const pool = (try @import("../store/zone_disk.zig").openExistingChild(warm, "a")) orelse return false;
    defer pool.close();
    var buf: [32]u8 = undefined;
    const name = try std.fmt.bufPrint(&buf, "{s}.v2", .{id});
    return pool.plain(name);
}

fn buildReceipt(a: std.mem.Allocator, pool_id: []const u8, peer: []const u8, rec: record.Canonical) !proto.ZoneReceipt {
    const digest = try receipt_mod.computePayloadDigest(a, pool_id, rec);
    defer a.free(digest.bytes);
    const payload_hex = try a.dupe(u8, &digest.hex);
    var r: proto.ZoneReceipt = .{
        .format_version = 1,
        .pool_id = pool_id,
        .pool_incarnation = inc_uuid,
        .archive_node_id = peer,
        .memory_id = rec.memory.memory_id,
        .payload_sha256 = payload_hex,
        .stored_bytes = digest.bytes.len,
        .received_at_us = 1_792_200_000_000_000,
        .expires_at_us = 1_792_804_800_000_000,
        .receipt_sha256 = "",
    };
    const rhex = try receipt_mod.computeReceiptSha256(a, r);
    r.receipt_sha256 = try a.dupe(u8, &rhex);
    return r;
}

fn peekCanonical(owner: *Engine, a: std.mem.Allocator, mem_id: []const u8) !record.Canonical {
    const req = try s.request("memory.peek", "a", .{ .memory_id = mem_id }, null, false);
    defer t.allocator.free(req);
    const reply = try s.call(owner, req);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    var obj = reply.value.object.get("result").?.object;
    _ = obj.swapRemove("durability");
    _ = obj.swapRemove("telemetry");
    const parsed = try json.typed(record.Canonical, reply.arena.allocator(), .{ .object = obj });
    return @import("../protocol/clone.zig").deep(record.Canonical, a, parsed);
}

test "internal_capabilities advertises zone verbs exclusively and rejects malformed inputs" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    const hreq = try s.request("health.get", null, payload.Empty{}, null, false);
    defer t.allocator.free(hreq);
    const hreply = try s.call(owner, hreq);
    defer hreply.deinit();
    const res = hreply.value.object.get("result").?.object;
    for ([_][]const u8{ "internal.zone.demote", "internal.zone.promote", "internal.zone.stats" }) |verb| {
        try t.expect(hasCap(res.get("internal_capabilities").?.array.items, verb));
        try t.expect(!hasCap(res.get("capabilities").?.array.items, verb));
    }
    try verifyInvalidZoneInputs(owner);
}

fn hasCap(items: []const std.json.Value, target: []const u8) bool {
    for (items) |item| if (std.mem.eql(u8, item.string, target)) return true;
    return false;
}

fn verifyInvalidZoneInputs(owner: *Engine) !void {
    const empty_demote = try s.request("internal.zone.demote", "a", .{ .target_zone = "warm", .memory_ids = &[_][]const u8{} }, &try s.id(), false);
    defer t.allocator.free(empty_demote);
    try expectError(owner, empty_demote, "invalid_request", false);
    const bad_rep = try s.request("internal.zone.demote", "a", .{ .target_zone = "cold", .memory_ids = &[_][]const u8{"1"}, .min_cold_replicas = @as(u8, 0) }, &try s.id(), false);
    defer t.allocator.free(bad_rep);
    try expectError(owner, bad_rep, "invalid_request", false);
    const bad_stats = try s.request("internal.zone.stats", "a", .{ .extra = true }, null, false);
    defer t.allocator.free(bad_stats);
    try expectError(owner, bad_stats, "invalid_request", false);
}

test "hot to warm demotion shrinks hot RAM and HNSW while warm on-demand recall and promote work" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    owner.registry.pools.get("a").?.vectors.threshold = 1;
    try putMem(owner, "1", "warm quantum lantern token alpha_9042", &vec_a, &ctx_a, false);
    try putMem(owner, "2", "hot baseline memory beta_1001", &vec_b, &ctx_b, false);
    try putMem(owner, "3", "hot baseline memory gamma_1002", &vec_c, &ctx_b, false);
    const before = try zoneStats(owner);
    defer before.deinit();
    const before_bytes = try u64Field(before.value.object.get("result").?.object, "hot_bytes", before.arena.allocator());
    try t.expectEqual(@as(usize, 3), owner.registry.pools.get("a").?.vectors.graph.?.len());
    const dreq = try s.request("internal.zone.demote", "a", .{ .target_zone = "warm", .memory_ids = &[_][]const u8{"1"} }, &try s.id(), false);
    defer t.allocator.free(dreq);
    try s.committed(owner, dreq);
    try verifyWarmStateAndRecall(owner, &root, before_bytes);
    try verifyWarmPromote(owner, &root);
}

fn verifyWarmStateAndRecall(owner: *Engine, root: *const s.Root, before_bytes: u64) !void {
    const after = try zoneStats(owner);
    defer after.deinit();
    const st = after.value.object.get("result").?.object;
    const aa = after.arena.allocator();
    try t.expectEqual(@as(u64, 2), try u64Field(st, "hot_count", aa));
    try t.expectEqual(@as(u64, 1), try u64Field(st, "warm_count", aa));
    try t.expect((try u64Field(st, "hot_bytes", aa)) < before_bytes);
    try t.expect((try u64Field(st, "warm_bytes", aa)) > 0);
    try t.expect(st.get("last_demote_us").? != .null);
    try t.expectEqual(@as(usize, 2), owner.registry.pools.get("a").?.vectors.graph.?.len());
    try t.expectEqual(@as(usize, 2), owner.registry.pools.get("a").?.context.rows.count());
    try t.expect(try warmFileExists(root, "1"));
    try verifyWarmReadsNoTouch(owner);
}

fn verifyWarmReadsNoTouch(owner: *Engine) !void {
    const peek_req = try s.request("memory.peek", "a", .{ .memory_id = "1" }, null, false);
    defer t.allocator.free(peek_req);
    const peek = try s.call(owner, peek_req);
    defer peek.deinit();
    try t.expectEqualStrings("ok", peek.value.object.get("status").?.string);
    const pres = peek.value.object.get("result").?.object;
    try t.expectEqualStrings("unobserved", pres.get("telemetry").?.string);
    try t.expectEqual(@as(u64, 0), try u64Field(pres, "access_count", peek.arena.allocator()));
    const sreq = try s.request("internal.memory.search", "a", .{ .query = "warm quantum lantern token alpha_9042", .top_k = @as(usize, 5) }, null, false);
    defer t.allocator.free(sreq);
    const srep = try s.call(owner, sreq);
    defer srep.deinit();
    try t.expectEqualStrings("1", srep.value.object.get("result").?.object.get("hits").?.array.items[0].object.get("memory_id").?.string);
    try verifyWarmVectorAndLexical(owner);
}

fn verifyWarmVectorAndLexical(owner: *Engine) !void {
    const nreq = try s.request("internal.memory.nearest", "a", .{ .embedding = .{ .space_id = "caller", .values = &vec_a }, .limit = @as(usize, 5), .minimum_score = @as(f64, 0.9) }, null, false);
    defer t.allocator.free(nreq);
    const nrep = try s.call(owner, nreq);
    defer nrep.deinit();
    try t.expectEqualStrings("1", nrep.value.object.get("result").?.object.get("hits").?.array.items[0].object.get("memory_id").?.string);
    const creq = try s.request("internal.memory.nearest_context", "a", .{ .embedding = .{ .space_id = "ctx-v1", .values = &ctx_a }, .limit = @as(usize, 5), .minimum_score = @as(f64, 0.9) }, null, false);
    defer t.allocator.free(creq);
    const crep = try s.call(owner, creq);
    defer crep.deinit();
    try t.expectEqualStrings("1", crep.value.object.get("result").?.object.get("hits").?.array.items[0].object.get("memory_id").?.string);
    const lreq = try s.request("internal.memory.lexical", "a", .{ .query = "alpha_9042", .limit = @as(usize, 5) }, null, false);
    defer t.allocator.free(lreq);
    const lrep = try s.call(owner, lreq);
    defer lrep.deinit();
    try t.expectEqualStrings("1", lrep.value.object.get("result").?.object.get("hits").?.array.items[0].object.get("memory_id").?.string);
}

fn verifyWarmPromote(owner: *Engine, root: *const s.Root) !void {
    const preq = try s.request("internal.zone.promote", "a", .{ .memory_ids = &[_][]const u8{ "1", "999" } }, &try s.id(), false);
    defer t.allocator.free(preq);
    const prep = try s.call(owner, preq);
    defer prep.deinit();
    try t.expectEqualStrings("committed", prep.value.object.get("status").?.string);
    const res = prep.value.object.get("result").?.object;
    try t.expectEqualStrings("1", res.get("promoted").?.array.items[0].string);
    try t.expectEqualStrings("999", res.get("skipped_absent").?.array.items[0].string);
    try t.expect(!try warmFileExists(root, "1"));
    const st = try zoneStats(owner);
    defer st.deinit();
    const obj = st.value.object.get("result").?.object;
    try t.expectEqual(@as(u64, 3), try u64Field(obj, "hot_count", st.arena.allocator()));
    try t.expectEqual(@as(u64, 0), try u64Field(obj, "warm_count", st.arena.allocator()));
}

test "pinned records never demote and absent records are reported in skipped_absent" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    try putMem(owner, "1", "pinned core fact", &vec_a, null, true);
    try putMem(owner, "2", "regular fact", &vec_b, null, false);
    const dreq = try s.request("internal.zone.demote", "a", .{ .target_zone = "warm", .memory_ids = &[_][]const u8{ "1", "2", "99" } }, &try s.id(), false);
    defer t.allocator.free(dreq);
    const reply = try s.call(owner, dreq);
    defer reply.deinit();
    try t.expectEqualStrings("committed", reply.value.object.get("status").?.string);
    const res = reply.value.object.get("result").?.object;
    try t.expectEqualStrings("2", res.get("demoted").?.array.items[0].string);
    try t.expectEqualStrings("1", res.get("skipped_pinned").?.array.items[0].string);
    try t.expectEqualStrings("99", res.get("skipped_absent").?.array.items[0].string);
    const st = try zoneStats(owner);
    defer st.deinit();
    const obj = st.value.object.get("result").?.object;
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "hot_count", st.arena.allocator()));
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "warm_count", st.arena.allocator()));
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "pinned_count", st.arena.allocator()));
}

test "warm to cold offload fails closed on missing, duplicate-peer, or tampered receipts" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    try putMem(owner, "1", "must never lose last copy", &vec_a, null, false);
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const rec = try peekCanonical(owner, arena.allocator(), "1");
    const dwarm = try s.request("internal.zone.demote", "a", .{ .target_zone = "warm", .memory_ids = &[_][]const u8{"1"} }, &try s.id(), false);
    defer t.allocator.free(dwarm);
    try s.committed(owner, dwarm);
    const valid_r = try buildReceipt(arena.allocator(), "a", peer_1, rec);
    try verifyRejectedColdOffloads(owner, &root, valid_r);
}

fn verifyRejectedColdOffloads(owner: *Engine, root: *const s.Root, valid_r: proto.ZoneReceipt) !void {
    const no_r = try s.request("internal.zone.demote", "a", .{ .target_zone = "cold", .memory_ids = &[_][]const u8{"1"} }, &try s.id(), false);
    defer t.allocator.free(no_r);
    try expectError(owner, no_r, "unverified_cold_offload", false);
    const dup_peer = try s.request("internal.zone.demote", "a", .{ .target_zone = "cold", .memory_ids = &[_][]const u8{"1"}, .min_cold_replicas = @as(u8, 2), .receipts = &[_]proto.ZoneReceipt{ valid_r, valid_r } }, &try s.id(), false);
    defer t.allocator.free(dup_peer);
    try expectError(owner, dup_peer, "unverified_cold_offload", false);
    var bad_payload = valid_r;
    bad_payload.payload_sha256 = "0" ** 64;
    const bp_req = try s.request("internal.zone.demote", "a", .{ .target_zone = "cold", .memory_ids = &[_][]const u8{"1"}, .receipts = &[_]proto.ZoneReceipt{bad_payload} }, &try s.id(), false);
    defer t.allocator.free(bp_req);
    try expectError(owner, bp_req, "unverified_cold_offload", false);
    var bad_sig = valid_r;
    bad_sig.receipt_sha256 = "f" ** 64;
    const bs_req = try s.request("internal.zone.demote", "a", .{ .target_zone = "cold", .memory_ids = &[_][]const u8{"1"}, .receipts = &[_]proto.ZoneReceipt{bad_sig} }, &try s.id(), false);
    defer t.allocator.free(bs_req);
    try expectError(owner, bs_req, "unverified_cold_offload", false);
    const st = try zoneStats(owner);
    defer st.deinit();
    const obj = st.value.object.get("result").?.object;
    try t.expectEqual(@as(u64, 4), try u64Field(obj, "cold_offload_deferred_count", st.arena.allocator()));
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "warm_count", st.arena.allocator()));
    try t.expect(try warmFileExists(root, "1"));
}

test "verified cold offload creates stub, rejects tampered restore, and promotes verified restore" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    try putMem(owner, "1", "archived canonical body", &vec_a, null, false);
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const rec = try peekCanonical(owner, arena.allocator(), "1");
    const dw = try s.request("internal.zone.demote", "a", .{ .target_zone = "warm", .memory_ids = &[_][]const u8{"1"} }, &try s.id(), false);
    defer t.allocator.free(dw);
    try s.committed(owner, dw);
    const r1 = try buildReceipt(arena.allocator(), "a", peer_1, rec);
    const r2 = try buildReceipt(arena.allocator(), "a", peer_2, rec);
    const dc = try s.request("internal.zone.demote", "a", .{ .target_zone = "cold", .memory_ids = &[_][]const u8{"1"}, .min_cold_replicas = @as(u8, 2), .receipts = &[_]proto.ZoneReceipt{ r1, r2 } }, &try s.id(), false);
    defer t.allocator.free(dc);
    try s.committed(owner, dc);
    try verifyColdStubAndRestore(owner, &root, rec);
}

fn verifyColdStubAndRestore(owner: *Engine, root: *const s.Root, rec: record.Canonical) !void {
    try t.expect(!try warmFileExists(root, "1"));
    const st1 = try zoneStats(owner);
    defer st1.deinit();
    const o1 = st1.value.object.get("result").?.object;
    try t.expectEqual(@as(u64, 1), try u64Field(o1, "cold_stub_count", st1.arena.allocator()));
    try t.expectEqual(@as(u64, 0), try u64Field(o1, "warm_count", st1.arena.allocator()));
    var tampered = rec;
    tampered.memory.content = "tampered archived body";
    const bad_prom = try s.request("internal.zone.promote", "a", .{ .memory_ids = &[_][]const u8{"1"}, .restored_records = &[_]record.Canonical{tampered} }, &try s.id(), false);
    defer t.allocator.free(bad_prom);
    try expectError(owner, bad_prom, "cold_integrity_mismatch", false);
    const ok_prom = try s.request("internal.zone.promote", "a", .{ .memory_ids = &[_][]const u8{"1"}, .restored_records = &[_]record.Canonical{rec} }, &try s.id(), false);
    defer t.allocator.free(ok_prom);
    try s.committed(owner, ok_prom);
    const st2 = try zoneStats(owner);
    defer st2.deinit();
    const o2 = st2.value.object.get("result").?.object;
    try t.expectEqual(@as(u64, 1), try u64Field(o2, "hot_count", st2.arena.allocator()));
    try t.expectEqual(@as(u64, 0), try u64Field(o2, "cold_stub_count", st2.arena.allocator()));
}

test "wal replay, checkpoint recovery, and memory.delete preserve and clean hot, warm, and cold zones" {
    var root = try s.Root.create();
    defer root.deinit();
    try setupThreeZones(&root);
    try verifyRecoveredThreeZones(&root, true);
    try verifyRecoveredThreeZones(&root, false);
    try verifyDeleteAcrossZones(&root);
}

fn setupThreeZones(root: *const s.Root) !void {
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    try putMem(owner, "1", "stays hot", &vec_a, null, false);
    try putMem(owner, "2", "stays warm", &vec_b, null, false);
    try putMem(owner, "3", "goes cold", &vec_c, null, false);
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const rec3 = try peekCanonical(owner, arena.allocator(), "3");
    const dw = try s.request("internal.zone.demote", "a", .{ .target_zone = "warm", .memory_ids = &[_][]const u8{ "2", "3" } }, &try s.id(), false);
    defer t.allocator.free(dw);
    try s.committed(owner, dw);
    const r3 = try buildReceipt(arena.allocator(), "a", peer_1, rec3);
    const dc = try s.request("internal.zone.demote", "a", .{ .target_zone = "cold", .memory_ids = &[_][]const u8{"3"}, .receipts = &[_]proto.ZoneReceipt{r3} }, &try s.id(), false);
    defer t.allocator.free(dc);
    try s.committed(owner, dc);
}

fn verifyRecoveredThreeZones(root: *const s.Root, build_checkpoint: bool) !void {
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    const st = try zoneStats(owner);
    defer st.deinit();
    const obj = st.value.object.get("result").?.object;
    const aa = st.arena.allocator();
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "hot_count", aa));
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "warm_count", aa));
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "cold_stub_count", aa));
    try t.expect(try warmFileExists(root, "2"));
    try t.expect(!try warmFileExists(root, "3"));
    const peek2 = try s.request("memory.peek", "a", .{ .memory_id = "2" }, null, false);
    defer t.allocator.free(peek2);
    const rep2 = try s.call(owner, peek2);
    defer rep2.deinit();
    try t.expectEqualStrings("ok", rep2.value.object.get("status").?.string);
    if (build_checkpoint) {
        const cp = try @import("../storage/checkpoint.zig").reconstruct(owner.journal, owner.root, .until_deadline, time.nanoTimestamp() + 5 * std.time.ns_per_s);
        cp.deinit();
    }
}

fn verifyDeleteAcrossZones(root: *const s.Root) !void {
    {
        const owner = try Engine.open(t.allocator, root.path);
        defer s.stop(owner);
        s.manual(owner);
        const del2 = try s.request("memory.delete", "a", .{ .memory_id = "2" }, &try s.id(), false);
        defer t.allocator.free(del2);
        try s.committed(owner, del2);
        const del3 = try s.request("memory.delete", "a", .{ .memory_id = "3" }, &try s.id(), false);
        defer t.allocator.free(del3);
        try s.committed(owner, del3);
        try t.expect(!try warmFileExists(root, "2"));
    }
    const reopened = try Engine.open(t.allocator, root.path);
    defer s.stop(reopened);
    const st = try zoneStats(reopened);
    defer st.deinit();
    const obj = st.value.object.get("result").?.object;
    const aa = st.arena.allocator();
    try t.expectEqual(@as(u64, 1), try u64Field(obj, "hot_count", aa));
    try t.expectEqual(@as(u64, 0), try u64Field(obj, "warm_count", aa));
    try t.expectEqual(@as(u64, 0), try u64Field(obj, "cold_stub_count", aa));
}

fn putExpAt(owner: *Engine, id: []const u8, content: []const u8, vec: []const f32, occurred_at_us: u64) !void {
    const req = try s.request("experience.put", "a", .{
        .session = .{ .kind = "chat", .id = "s1" },
        .occurred_at_us = occurred_at_us,
        .memories = &[_]struct { memory_id: []const u8, content: []const u8, embedding: record.Embedding }{
            .{ .memory_id = id, .content = content, .embedding = .{ .space_id = "caller", .values = vec } },
        },
    }, &try s.id(), false);
    defer t.allocator.free(req);
    try s.committed(owner, req);
}

test "time window predating oldest_hot_us triggers warm scan and demote operation_id is idempotent" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    try putExpAt(owner, "1", "older warm hit", &vec_a, 1_700_000_000_000_000);
    try putExpAt(owner, "2", "newer hot hit", &vec_c, 1_750_000_000_000_000);
    const op = try s.id();
    const dreq = try s.request("internal.zone.demote", "a", .{ .target_zone = "warm", .memory_ids = &[_][]const u8{"1"} }, &op, false);
    defer t.allocator.free(dreq);
    try s.committed(owner, dreq);
    const dup = try s.call(owner, dreq);
    defer dup.deinit();
    try t.expectEqualStrings("committed", dup.value.object.get("status").?.string);
    try t.expectEqualStrings("1", dup.value.object.get("result").?.object.get("demoted").?.array.items[0].string);
    const nreq = try s.request("internal.memory.nearest", "a", .{
        .embedding = .{ .space_id = "caller", .values = &vec_a },
        .limit = @as(usize, 1),
        .minimum_score = @as(f64, 0.5),
        .since_us = @as(u64, 1_699_000_000_000_000),
        .until_us = @as(u64, 1_760_000_000_000_000),
    }, null, false);
    defer t.allocator.free(nreq);
    const nrep = try s.call(owner, nreq);
    defer nrep.deinit();
    try t.expectEqualStrings("1", nrep.value.object.get("result").?.object.get("hits").?.array.items[0].object.get("memory_id").?.string);
}
