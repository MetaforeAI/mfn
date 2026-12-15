//! Phase 2A experience.replicate wire primitive, embedder_mismatch fencing, and local_only outbox anti-loop.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const json = @import("../protocol/json.zig");
const time = @import("../../platform/time.zig");

const vec_a = [_]f32{ 0.6, 0.8 };
const vec_b = [_]f32{ 0.8, 0.6 };
const vec_3d = [_]f32{ 1.0, 0.0, 0.0 };
const ctx_a = [_]f32{ 0.0, 1.0, 0.0 };
const ctx_b = [_]f32{ 1.0, 0.0, 0.0 };
const session_s1 = .{ .kind = "chat", .id = "s1" };
const peer_a = "spoke-01-550e8400-e29b-41d4-a716-446655440000";
const peer_b = "peer-02-6ba7b810-9dad-11d1-80b4-00c04fd430c8";
const hash_a = "0123456789abcdef" ** 4;
const hash_b = "fedcba9876543210" ** 4;
const historical_us: u64 = 1_792_200_000_000_000;

const Emb = struct { space_id: []const u8, values: []const f32 };
const RepMem = struct {
    memory_id: []const u8,
    content: []const u8,
    embedding: Emb,
    context_embedding: ?Emb = null,
    tags: []const []const u8 = &.{},
};

fn mem(id: []const u8, content: []const u8, space: []const u8, vals: []const f32, ctx: ?Emb) RepMem {
    return .{ .memory_id = id, .content = content, .embedding = .{ .space_id = space, .values = vals }, .context_embedding = ctx, .tags = &.{"scope:alpha"} };
}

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

fn repBody(op_id: []const u8, mems: []const RepMem, origin_node_id: []const u8, origin_seq: u64, pool_inc: ?u64, intent_hash: ?[]const u8) ![]u8 {
    return s.request("experience.replicate", "a", .{
        .intent_hash = intent_hash,
        .session = session_s1,
        .occurred_at_us = historical_us,
        .pool_incarnation = pool_inc,
        .memories = mems,
        .origin_node_id = origin_node_id,
        .origin_seq = origin_seq,
    }, op_id, false);
}

fn localPutBody(op_id: []const u8, mems: []const RepMem) ![]u8 {
    return s.request("experience.put", "a", .{
        .session = session_s1,
        .occurred_at_us = historical_us,
        .memories = mems,
    }, op_id, false);
}

fn scanOutbox(owner: *Engine, after_seq: u64, limit: usize, local_only: ?bool) !std.json.Parsed(std.json.Value) {
    const body = if (local_only) |flag|
        try s.request("internal.outbox.scan", null, .{ .after_seq = after_seq, .limit = limit, .local_only = flag }, null, false)
    else
        try s.request("internal.outbox.scan", null, .{ .after_seq = after_seq, .limit = limit }, null, false);
    defer t.allocator.free(body);
    return s.call(owner, body);
}

test "experience.replicate is advertised only in internal_capabilities and validates metadata strictly" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    const hreq = try s.request("health.get", null, @import("../protocol/payload.zig").Empty{}, null, false);
    defer t.allocator.free(hreq);
    const hreply = try s.call(owner, hreq);
    defer hreply.deinit();
    const res = hreply.value.object.get("result").?.object;
    var found_internal = false;
    for (res.get("internal_capabilities").?.array.items) |cap| {
        if (std.mem.eql(u8, cap.string, "experience.replicate")) found_internal = true;
    }
    try t.expect(found_internal);
    for (res.get("capabilities").?.array.items) |cap| try t.expect(!std.mem.eql(u8, cap.string, "experience.replicate"));
    try verifyInvalidReplicationInputs(owner);
}

fn verifyInvalidReplicationInputs(owner: *Engine) !void {
    const m = [_]RepMem{mem("1", "hi", "caller", &vec_a, null)};
    const long_id = "n" ** 129;
    for ([_][]const u8{ "", long_id, "bad\x01node", "bad\x7fnode", "utf8-\xc3\xa9" }) |bad_node| {
        const b = try repBody(&try s.id(), &m, bad_node, 1, null, null);
        defer t.allocator.free(b);
        try expectError(owner, b, "invalid_request", false);
    }
    const zero_seq = try repBody(&try s.id(), &m, peer_a, 0, null, null);
    defer t.allocator.free(zero_seq);
    try expectError(owner, zero_seq, "invalid_request", false);
    const no_pool = try s.request("experience.replicate", null, .{
        .session = session_s1,
        .occurred_at_us = historical_us,
        .memories = &m,
        .origin_node_id = peer_a,
        .origin_seq = @as(u64, 1),
    }, &try s.id(), false);
    defer t.allocator.free(no_pool);
    try expectError(owner, no_pool, "invalid_request", false);
}

test "experience.replicate commits canonical primary and context vectors and serves peek, search, and nearest" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    const mems = [_]RepMem{
        mem("10", "replicated quantum memory", "caller", &vec_a, .{ .space_id = "ctx-v1", .values = &ctx_a }),
        mem("11", "replicated second turn", "caller", &vec_b, .{ .space_id = "ctx-v1", .values = &ctx_b }),
    };
    const body = try repBody(&try s.id(), &mems, peer_a, 7, 1, hash_a);
    defer t.allocator.free(body);
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("committed", reply.value.object.get("status").?.string);
    const res = reply.value.object.get("result").?.object;
    const aa = reply.arena.allocator();
    try t.expectEqualStrings("experience.replicate", res.get("operation").?.string);
    try t.expectEqual(@as(u64, 1), try u64Field(res, "pool_incarnation", aa));
    try t.expectEqual(@as(u64, 1), try u64Field(res, "outbox_seq", aa));
    try t.expectEqual(@as(usize, 2), res.get("memory_ids").?.array.items.len);
    try verifyReplicatedReadable(owner);
}

fn verifyReplicatedReadable(owner: *Engine) !void {
    const peek_req = try s.request("memory.peek", "a", .{ .memory_id = "10" }, null, false);
    defer t.allocator.free(peek_req);
    const peek = try s.call(owner, peek_req);
    defer peek.deinit();
    try t.expectEqualStrings("ok", peek.value.object.get("status").?.string);
    const pres = peek.value.object.get("result").?.object;
    try t.expectEqual(historical_us, try u64Field(pres, "occurred_at_us", peek.arena.allocator()));
    const mem_obj = pres.get("memory").?.object;
    try t.expectEqualStrings("replicated quantum memory", mem_obj.get("content").?.string);
    try t.expectEqualStrings("ctx-v1", mem_obj.get("context_embedding").?.object.get("space_id").?.string);
    try verifySearchAndNearest(owner, "10");
    const scan = try scanOutbox(owner, 0, 10, false);
    defer scan.deinit();
    const items = scan.value.object.get("result").?.object.get("entries").?.array.items;
    try t.expectEqual(@as(usize, 1), items.len);
    try t.expectEqualStrings(peer_a, items[0].object.get("origin_node_id").?.string);
    try t.expectEqual(@as(u64, 7), try u64Field(items[0].object, "origin_seq", scan.arena.allocator()));
}

fn verifySearchAndNearest(owner: *Engine, want_id: []const u8) !void {
    const sreq = try s.request("internal.memory.search", "a", .{ .query = "replicated quantum memory", .top_k = @as(usize, 5) }, null, false);
    defer t.allocator.free(sreq);
    const srep = try s.call(owner, sreq);
    defer srep.deinit();
    const shits = srep.value.object.get("result").?.object.get("hits").?.array.items;
    try t.expectEqual(@as(usize, 1), shits.len);
    try t.expectEqualStrings(want_id, shits[0].object.get("memory_id").?.string);
    const nreq = try s.request("internal.memory.nearest", "a", .{ .embedding = .{ .space_id = "caller", .values = &vec_a }, .limit = @as(usize, 2) }, null, false);
    defer t.allocator.free(nreq);
    const nrep = try s.call(owner, nreq);
    defer nrep.deinit();
    const nhits = nrep.value.object.get("result").?.object.get("hits").?.array.items;
    try t.expect(nhits.len >= 1);
    try t.expectEqualStrings(want_id, nhits[0].object.get("memory_id").?.string);
    const creq = try s.request("internal.memory.nearest_context", "a", .{ .embedding = .{ .space_id = "ctx-v1", .values = &ctx_a }, .limit = @as(usize, 2) }, null, false);
    defer t.allocator.free(creq);
    const crep = try s.call(owner, creq);
    defer crep.deinit();
    const chits = crep.value.object.get("result").?.object.get("hits").?.array.items;
    try t.expect(chits.len >= 1);
    try t.expectEqualStrings(want_id, chits[0].object.get("memory_id").?.string);
}

test "experience.replicate rejects vector space mismatch with embedder_mismatch and leaves store untouched" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    const seed = try repBody(&try s.id(), &.{mem("1", "seed", "caller", &vec_a, .{ .space_id = "ctx-v1", .values = &ctx_a })}, peer_a, 1, 1, null);
    defer t.allocator.free(seed);
    try s.committed(owner, seed);
    const bad_space = try repBody(&try s.id(), &.{mem("2", "wrong space", "other-space", &vec_a, null)}, peer_a, 2, 1, null);
    defer t.allocator.free(bad_space);
    try expectError(owner, bad_space, "embedder_mismatch", false);
    const bad_dim = try repBody(&try s.id(), &.{mem("3", "wrong dim", "caller", &vec_3d, null)}, peer_a, 3, 1, null);
    defer t.allocator.free(bad_dim);
    try expectError(owner, bad_dim, "embedder_mismatch", false);
    const partial = try repBody(&try s.id(), &.{
        mem("4", "good first", "caller", &vec_a, null),
        mem("5", "bad second", "wrong-space", &vec_b, null),
    }, peer_a, 4, 1, null);
    defer t.allocator.free(partial);
    try expectError(owner, partial, "embedder_mismatch", false);
    const bad_ctx = try repBody(&try s.id(), &.{mem("6", "wrong ctx", "caller", &vec_a, .{ .space_id = "ctx-other", .values = &ctx_a })}, peer_a, 5, 1, null);
    defer t.allocator.free(bad_ctx);
    try expectError(owner, bad_ctx, "embedder_mismatch", false);
    const stale_inc = try repBody(&try s.id(), &.{mem("7", "stale inc", "caller", &vec_a, null)}, peer_a, 6, 99, null);
    defer t.allocator.free(stale_inc);
    try expectError(owner, stale_inc, "conflict", false);
    try verifyStoreUntouchedAfterRejects(owner);
}

fn verifyStoreUntouchedAfterRejects(owner: *Engine) !void {
    const deadline = time.nanoTimestamp() + std.time.ns_per_s;
    for ([_]u64{ 2, 3, 4, 5, 6, 7 }) |mid| {
        try t.expect((try s.get(owner.registry, "a", mid, deadline)) == null);
    }
    const scan = try scanOutbox(owner, 0, 10, false);
    defer scan.deinit();
    try t.expectEqual(@as(usize, 1), scan.value.object.get("result").?.object.get("entries").?.array.items.len);
}

test "experience.replicate deduplicates identical (operation_id, intent_hash) and refuses mismatched intent_hash" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    const op1 = try s.id();
    const mems = [_]RepMem{mem("20", "idempotent content", "caller", &vec_a, null)};
    const first = try repBody(&op1, &mems, peer_a, 10, 1, hash_a);
    defer t.allocator.free(first);
    try expectRepSeq(owner, first, 1, 1);
    try expectRepSeq(owner, first, 1, 1);
    const diff_hash = try repBody(&op1, &mems, peer_a, 10, 1, hash_b);
    defer t.allocator.free(diff_hash);
    try expectError(owner, diff_hash, "conflict", false);
    const diff_content = try repBody(&op1, &.{mem("20", "altered content", "caller", &vec_a, null)}, peer_a, 10, 1, hash_a);
    defer t.allocator.free(diff_content);
    try expectError(owner, diff_content, "conflict", false);
    const scan = try scanOutbox(owner, 0, 10, false);
    defer scan.deinit();
    try t.expectEqual(@as(usize, 1), scan.value.object.get("result").?.object.get("entries").?.array.items.len);
}

fn expectRepSeq(owner: *Engine, body: []const u8, want_seq: u64, want_head: u64) !void {
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("committed", reply.value.object.get("status").?.string);
    const res = reply.value.object.get("result").?.object;
    const aa = reply.arena.allocator();
    try t.expectEqual(want_seq, try u64Field(res, "outbox_seq", aa));
    try t.expectEqual(want_head, try u64Field(res, "session_head", aa));
}

test "internal.outbox.scan local_only excludes replicated entries while preserving default scan and pagination" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    try seedMixedOutbox(owner);
    const all_default = try scanOutbox(owner, 0, 10, null);
    defer all_default.deinit();
    const all_entries = all_default.value.object.get("result").?.object.get("entries").?.array.items;
    try t.expectEqual(@as(usize, 5), all_entries.len);
    try t.expect(all_entries[0].object.get("origin_node_id") == null);
    try t.expectEqualStrings(peer_a, all_entries[1].object.get("origin_node_id").?.string);
    try t.expect(all_entries[2].object.get("origin_node_id") == null);
    try t.expectEqualStrings(peer_b, all_entries[3].object.get("origin_node_id").?.string);
    try verifyLocalOnlyPagination(owner);
}

fn seedMixedOutbox(owner: *Engine) !void {
    const l1 = try localPutBody(&try s.id(), &.{mem("1", "local one", "caller", &vec_a, null)});
    defer t.allocator.free(l1);
    try s.committed(owner, l1);
    const r2 = try repBody(&try s.id(), &.{mem("2", "rep two", "caller", &vec_b, null)}, peer_a, 1, 1, null);
    defer t.allocator.free(r2);
    try s.committed(owner, r2);
    const l3 = try localPutBody(&try s.id(), &.{mem("3", "local three", "caller", &vec_a, null)});
    defer t.allocator.free(l3);
    try s.committed(owner, l3);
    const r4 = try repBody(&try s.id(), &.{mem("4", "rep four", "caller", &vec_b, null)}, peer_b, 2, 1, null);
    defer t.allocator.free(r4);
    try s.committed(owner, r4);
    const l5 = try localPutBody(&try s.id(), &.{mem("5", "local five", "caller", &vec_a, null)});
    defer t.allocator.free(l5);
    try s.committed(owner, l5);
}

fn verifyLocalOnlyPagination(owner: *Engine) !void {
    const p1 = try scanOutbox(owner, 0, 2, true);
    defer p1.deinit();
    const r1 = p1.value.object.get("result").?.object;
    const e1 = r1.get("entries").?.array.items;
    try t.expect(r1.get("has_more").?.bool);
    try t.expectEqual(@as(usize, 2), e1.len);
    try t.expectEqual(@as(u64, 1), try u64Field(e1[0].object, "outbox_seq", p1.arena.allocator()));
    try t.expectEqual(@as(u64, 3), try u64Field(e1[1].object, "outbox_seq", p1.arena.allocator()));
    const p2 = try scanOutbox(owner, 3, 2, true);
    defer p2.deinit();
    const r2 = p2.value.object.get("result").?.object;
    const e2 = r2.get("entries").?.array.items;
    try t.expect(!r2.get("has_more").?.bool);
    try t.expectEqual(@as(usize, 1), e2.len);
    try t.expectEqual(@as(u64, 5), try u64Field(e2[0].object, "outbox_seq", p2.arena.allocator()));
}

test "WAL replay and checkpoint recovery preserve replicated records and origin_node_id anti-loop tags" {
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    s.manual(owned.value.?);
    try s.callerPool(owned.value.?, 2);
    const l1 = try localPutBody(&try s.id(), &.{mem("30", "local genesis", "caller", &vec_a, null)});
    defer t.allocator.free(l1);
    try s.committed(owned.value.?, l1);
    const op_rep = try s.id();
    const r2 = try repBody(&op_rep, &.{mem("31", "replicated quantum record", "caller", &vec_b, .{ .space_id = "ctx-v1", .values = &ctx_a })}, peer_a, 9, 1, hash_a);
    defer t.allocator.free(r2);
    try s.committed(owned.value.?, r2);
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try checkLegacyAndCorruptOriginWal(layer);
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try verifyRecoveredReplication(owned.value.?, r2, &op_rep);
    const snap = try @import("snapshots.zig").create(owned.value.?, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try verifyRecoveredReplication(owned.value.?, r2, &op_rep);
}

fn verifyRecoveredReplication(owner: *Engine, rep_body: []const u8, op_rep: []const u8) !void {
    const all = try scanOutbox(owner, 0, 10, false);
    defer all.deinit();
    const entries = all.value.object.get("result").?.object.get("entries").?.array.items;
    try t.expectEqual(@as(usize, 2), entries.len);
    try t.expect(entries[0].object.get("origin_node_id") == null);
    try t.expectEqualStrings(peer_a, entries[1].object.get("origin_node_id").?.string);
    const local = try scanOutbox(owner, 0, 10, true);
    defer local.deinit();
    const l_entries = local.value.object.get("result").?.object.get("entries").?.array.items;
    try t.expectEqual(@as(usize, 1), l_entries.len);
    try t.expectEqual(@as(u64, 1), try u64Field(l_entries[0].object, "outbox_seq", local.arena.allocator()));
    try expectRepSeq(owner, rep_body, 2, 2);
    const diff_hash = try repBody(op_rep, &.{mem("31", "replicated quantum record", "caller", &vec_b, .{ .space_id = "ctx-v1", .values = &ctx_a })}, peer_a, 9, 1, hash_b);
    defer t.allocator.free(diff_hash);
    try expectError(owner, diff_hash, "conflict", false);
    const peek_req = try s.request("memory.peek", "a", .{ .memory_id = "31" }, null, false);
    defer t.allocator.free(peek_req);
    const peek = try s.call(owner, peek_req);
    defer peek.deinit();
    try t.expectEqualStrings("replicated quantum record", peek.value.object.get("result").?.object.get("memory").?.object.get("content").?.string);
}

fn checkLegacyAndCorruptOriginWal(layer: []const u8) !void {
    const wal = try s.readFile(layer, "journal.v2");
    defer t.allocator.free(wal);
    const all = try s.frames(wal);
    defer t.allocator.free(all);
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    for (all) |item| {
        if (item.attachment.len == 0) continue;
        const parsed = try json.parse(a, item.json);
        const obj = parsed.value.object.get("payload").?.object;
        if (obj.get("origin_node_id") == null) continue;
        var stripped: std.json.ObjectMap = .empty;
        for (obj.keys(), obj.values()) |k, v| {
            if (!std.mem.eql(u8, k, "origin_node_id") and !std.mem.eql(u8, k, "origin_seq")) try stripped.put(a, k, v);
        }
        const legacy = try @import("stored_experience.zig").decode(a, .{ .object = stripped }, item.attachment);
        try t.expect(legacy.origin_node_id == null and legacy.origin_seq == null);
        try stripped.put(a, "origin_node_id", .{ .string = "bad\x01id" });
        try t.expectError(error.CorruptStorage, @import("stored_experience.zig").decode(a, .{ .object = stripped }, item.attachment));
        try stripped.put(a, "origin_node_id", .{ .string = peer_a });
        try stripped.put(a, "origin_seq", .{ .number_string = "0" });
        try t.expectError(error.CorruptStorage, @import("stored_experience.zig").decode(a, .{ .object = stripped }, item.attachment));
        return;
    }
    return error.TestUnexpectedResult;
}
