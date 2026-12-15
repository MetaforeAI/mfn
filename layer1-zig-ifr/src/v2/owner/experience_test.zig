//! D2.1 immutability, D2.2 pool incarnations, and D2.3 atomic experience intake & outbox.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const json = @import("../protocol/json.zig");
const time = @import("../../platform/time.zig");

const vec_a = [_]f32{ 0.6, 0.8 };
const vec_b = [_]f32{ 0.8, 0.6 };
const session_s1 = .{ .kind = "chat", .id = "s1" };
const Empty = struct {};
const TestMem = struct {
    memory_id: []const u8,
    content: []const u8,
    embedding: struct { space_id: []const u8, values: []const f32 },
};

fn makeMem(id: []const u8, content: []const u8, vec: []const f32) TestMem {
    return .{ .memory_id = id, .content = content, .embedding = .{ .space_id = "caller", .values = vec } };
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

fn putMemory(memory_id: []const u8, content: []const u8, vec: []const f32) ![]u8 {
    return s.request("memory.put", "a", makeMem(memory_id, content, vec), &try s.id(), false);
}

fn expPutBody(op_id: []const u8, mems: []const TestMem, pool_inc: ?u64) ![]u8 {
    return s.request("experience.put", "a", .{
        .session = session_s1,
        .occurred_at_us = @as(u64, 1792200000000000),
        .pool_incarnation = pool_inc,
        .memories = mems,
    }, op_id, false);
}

test "D2.1 memory.put conflicts on differing content or embedding and stays idempotent on identical data" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    const first = try putMemory("7", "alpha", &vec_a);
    defer t.allocator.free(first);
    try s.committed(owner, first);
    const diff_content = try putMemory("7", "beta", &vec_a);
    defer t.allocator.free(diff_content);
    try expectError(owner, diff_content, "conflict", false);
    const diff_vec = try putMemory("7", "alpha", &vec_b);
    defer t.allocator.free(diff_vec);
    try expectError(owner, diff_vec, "conflict", false);
    const identical = try putMemory("7", "alpha", &vec_a);
    defer t.allocator.free(identical);
    try s.committed(owner, identical);
    const held = (try s.get(owner.registry, "a", 7, time.nanoTimestamp() + std.time.ns_per_s)).?;
    defer held.deinit();
    try t.expectEqualStrings("alpha", held.content());
}

test "D2.2 pool incarnation advances monotonically across put, delete, checkpoint, and restart" {
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    s.manual(owned.value.?);
    const pool_payload = .{ .capacity = @as(usize, 8), .vector_space = .{ .id = "caller", .dimensions = @as(usize, 2), .mode = "caller" } };
    try t.expectEqual(@as(u64, 1), try commitPoolIncarnation(owned.value.?, "pool.put", pool_payload));
    try t.expectEqual(@as(u64, 2), try commitPoolIncarnation(owned.value.?, "pool.put", pool_payload));
    try checkPoolReads(owned.value.?, 2);
    try t.expectEqual(@as(u64, 3), try commitPoolIncarnation(owned.value.?, "pool.delete", Empty{}));
    const snap = try @import("snapshots.zig").create(owned.value.?, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try t.expectEqual(@as(u64, 4), try commitPoolIncarnation(owned.value.?, "pool.put", pool_payload));
    const stale = try expPutBody(&try s.id(), &.{makeMem("1", "x", &vec_a)}, 2);
    defer t.allocator.free(stale);
    try expectError(owned.value.?, stale, "conflict", false);
}

fn commitPoolIncarnation(owner: *Engine, op: []const u8, payload: anytype) !u64 {
    const body = try s.request(op, "a", payload, &try s.id(), false);
    defer t.allocator.free(body);
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("committed", reply.value.object.get("status").?.string);
    return u64Field(reply.value.object.get("result").?.object, "pool_incarnation", reply.arena.allocator());
}

fn checkPoolReads(owner: *Engine, expected: u64) !void {
    const get_body = try s.request("pool.get", "a", Empty{}, null, false);
    defer t.allocator.free(get_body);
    const got = try s.call(owner, get_body);
    defer got.deinit();
    try t.expectEqual(expected, try u64Field(got.value.object.get("result").?.object, "pool_incarnation", got.arena.allocator()));
    const insp_body = try s.request("internal.pool.inspect", "a", Empty{}, null, false);
    defer t.allocator.free(insp_body);
    const inspected = try s.call(owner, insp_body);
    defer inspected.deinit();
    try t.expectEqual(expected, try u64Field(inspected.value.object.get("result").?.object, "pool_incarnation", inspected.arena.allocator()));
}

test "D2.3 experience.put commits atomically and persists session head and outbox across restart" {
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    s.manual(owned.value.?);
    try s.callerPool(owned.value.?, 2);
    const op1 = try s.id();
    const body1 = try expPutBody(&op1, &.{ makeMem("10", "first", &vec_a), makeMem("11", "second", &vec_b) }, 1);
    defer t.allocator.free(body1);
    try checkExpResult(owned.value.?, body1, 1, 1, 1, 2);
    try checkExpResult(owned.value.?, body1, 1, 1, 1, 2);
    const conflict_body = try expPutBody(&try s.id(), &.{ makeMem("11", "changed", &vec_b), makeMem("12", "third", &vec_a) }, 1);
    defer t.allocator.free(conflict_body);
    try expectError(owned.value.?, conflict_body, "conflict", false);
    try t.expect((try s.get(owned.value.?.registry, "a", 12, time.nanoTimestamp() + std.time.ns_per_s)) == null);
    const body2 = try expPutBody(&try s.id(), &.{makeMem("12", "third", &vec_a)}, 1);
    defer t.allocator.free(body2);
    try checkExpResult(owned.value.?, body2, 1, 2, 2, 1);
    try ackAndVerifyRestart(&owned, root.path);
}

fn checkExpResult(owner: *Engine, body: []const u8, inc: u64, seq: u64, head: u64, count: usize) !void {
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("committed", reply.value.object.get("status").?.string);
    const res = reply.value.object.get("result").?.object;
    const aa = reply.arena.allocator();
    try t.expectEqual(inc, try u64Field(res, "pool_incarnation", aa));
    try t.expectEqual(seq, try u64Field(res, "outbox_seq", aa));
    try t.expectEqual(head, try u64Field(res, "session_head", aa));
    try t.expectEqual(count, res.get("memory_ids").?.array.items.len);
}

fn ackAndVerifyRestart(owned: *s.Owned, path: []const u8) !void {
    const ack_body = try s.request("internal.outbox.ack", null, .{ .up_to_seq = @as(u64, 1) }, &try s.id(), false);
    defer t.allocator.free(ack_body);
    try s.committed(owned.value.?, ack_body);
    const snap = try @import("snapshots.zig").create(owned.value.?, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned.* = try s.Owned.open(path);
    const reopened = owned.value.?;
    s.manual(reopened);
    const sess_body = try s.request("internal.session.recent", "a", .{ .session = session_s1, .limit = @as(usize, 10) }, null, false);
    defer t.allocator.free(sess_body);
    const sess = try s.call(reopened, sess_body);
    defer sess.deinit();
    const sres = sess.value.object.get("result").?.object;
    try t.expectEqual(@as(u64, 2), try u64Field(sres, "session_head", sess.arena.allocator()));
    try t.expectEqual(@as(usize, 2), sres.get("recent").?.array.items.len);
    const scan_body = try s.request("internal.outbox.scan", null, .{ .after_seq = @as(u64, 0), .limit = @as(usize, 10) }, null, false);
    defer t.allocator.free(scan_body);
    const scan = try s.call(reopened, scan_body);
    defer scan.deinit();
    const ores = scan.value.object.get("result").?.object;
    try t.expectEqual(@as(u64, 1), try u64Field(ores, "acked_seq", scan.arena.allocator()));
    try t.expectEqual(@as(usize, 1), ores.get("entries").?.array.items.len);
    try t.expectEqual(@as(u64, 2), try u64Field(ores.get("entries").?.array.items[0].object, "outbox_seq", scan.arena.allocator()));
}

test "D2.3 bounded outbox rejects experience.put with overloaded until ack frees capacity" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    owner.registry.outbox.max_entries = 2;
    const b1 = try expPutBody(&try s.id(), &.{makeMem("1", "one", &vec_a)}, null);
    defer t.allocator.free(b1);
    try s.committed(owner, b1);
    const b2 = try expPutBody(&try s.id(), &.{makeMem("2", "two", &vec_b)}, null);
    defer t.allocator.free(b2);
    try s.committed(owner, b2);
    const b3 = try expPutBody(&try s.id(), &.{makeMem("3", "three", &vec_a)}, null);
    defer t.allocator.free(b3);
    try expectError(owner, b3, "overloaded", true);
    try t.expect((try s.get(owner.registry, "a", 3, time.nanoTimestamp() + std.time.ns_per_s)) == null);
    const ack_body = try s.request("internal.outbox.ack", null, .{ .up_to_seq = @as(u64, 1) }, &try s.id(), false);
    defer t.allocator.free(ack_body);
    try s.committed(owner, ack_body);
    const b3_retry = try expPutBody(&try s.id(), &.{makeMem("3", "three", &vec_a)}, null);
    defer t.allocator.free(b3_retry);
    try checkExpResult(owner, b3_retry, 1, 3, 3, 1);
}

fn expPutWithHash(op_id: []const u8, mems: []const TestMem, intent_hash: ?[]const u8) ![]u8 {
    return s.request("experience.put", "a", .{
        .intent_hash = intent_hash,
        .session = session_s1,
        .occurred_at_us = @as(u64, 1792200000000000),
        .memories = mems,
    }, op_id, false);
}

fn checkOutboxHashes(owner: *Engine, first: []const u8) !void {
    const scan_body = try s.request("internal.outbox.scan", null, .{ .after_seq = @as(u64, 0), .limit = @as(usize, 10) }, null, false);
    defer t.allocator.free(scan_body);
    const scan = try s.call(owner, scan_body);
    defer scan.deinit();
    const entries = scan.value.object.get("result").?.object.get("entries").?.array.items;
    try t.expectEqual(@as(usize, 2), entries.len);
    try t.expectEqualStrings(first, entries[0].object.get("intent_hash").?.string);
    try t.expect(entries[1].object.get("intent_hash").? == .null);
}

fn checkLegacyStoredExperienceDecode(layer: []const u8) !void {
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
        var legacy: std.json.ObjectMap = .empty;
        for (obj.keys(), obj.values()) |k, v| {
            if (!std.mem.eql(u8, k, "intent_hash")) try legacy.put(a, k, v);
        }
        const decoded = try @import("stored_experience.zig").decode(a, .{ .object = legacy }, item.attachment);
        try t.expect(decoded.intent_hash == null);
        try legacy.put(a, "intent_hash", .{ .string = "NOT_HEX" });
        try t.expectError(error.CorruptStorage, @import("stored_experience.zig").decode(a, .{ .object = legacy }, item.attachment));
        return;
    }
    return error.TestUnexpectedResult;
}

test "D2.3 experience.put intent_hash round-trips through outbox scan, WAL replay, and checkpoint reopen" {
    const valid_hash = "0123456789abcdef" ** 4;
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    s.manual(owned.value.?);
    try s.callerPool(owned.value.?, 2);
    const bad_short = try expPutWithHash(&try s.id(), &.{makeMem("20", "bad", &vec_a)}, "0123456789abcdef");
    defer t.allocator.free(bad_short);
    try expectError(owned.value.?, bad_short, "invalid_request", false);
    const bad_upper = try expPutWithHash(&try s.id(), &.{makeMem("20", "bad", &vec_a)}, "0123456789ABCDEF" ** 4);
    defer t.allocator.free(bad_upper);
    try expectError(owned.value.?, bad_upper, "invalid_request", false);
    const bad_char = try expPutWithHash(&try s.id(), &.{makeMem("20", "bad", &vec_a)}, "g" ++ ("0" ** 63));
    defer t.allocator.free(bad_char);
    try expectError(owned.value.?, bad_char, "invalid_request", false);
    const ok_with = try expPutWithHash(&try s.id(), &.{makeMem("20", "hashed", &vec_a)}, valid_hash);
    defer t.allocator.free(ok_with);
    try checkExpResult(owned.value.?, ok_with, 1, 1, 1, 1);
    const ok_without = try expPutBody(&try s.id(), &.{makeMem("21", "plain", &vec_b)}, 1);
    defer t.allocator.free(ok_without);
    try checkExpResult(owned.value.?, ok_without, 1, 2, 2, 1);
    try checkOutboxHashes(owned.value.?, valid_hash);
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try checkLegacyStoredExperienceDecode(layer);
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try checkOutboxHashes(owned.value.?, valid_hash);
    const snap = try @import("snapshots.zig").create(owned.value.?, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try checkOutboxHashes(owned.value.?, valid_hash);
}

fn putWithRetention(owner: *Engine, id: []const u8, vec: []const f32, expires_at_us: ?u64) !void {
    const body = try s.request("memory.put", "a", .{
        .memory_id = id,
        .content = id,
        .embedding = .{ .space_id = "caller", .values = vec },
        .retention = .{ .pinned = false, .expires_at_us = expires_at_us },
    }, &try s.id(), false);
    defer t.allocator.free(body);
    try s.committed(owner, body);
}

test "internal.memory.recent returns newest live embeddings chronologically and skips expired and deleted" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    s.manual(owner);
    try s.callerPool(owner, 2);
    try putWithRetention(owner, "1", &vec_a, null);
    try putWithRetention(owner, "2", &vec_b, 1);
    try putWithRetention(owner, "3", &vec_a, null);
    try putWithRetention(owner, "4", &vec_b, null);
    try putWithRetention(owner, "5", &vec_a, null);
    const del = try s.request("memory.delete", "a", .{ .memory_id = "4" }, &try s.id(), false);
    defer t.allocator.free(del);
    try s.committed(owner, del);
    const bad = try s.request("internal.memory.recent", "a", .{ .limit = @as(usize, 0) }, null, false);
    defer t.allocator.free(bad);
    try expectError(owner, bad, "invalid_request", false);
    const req = try s.request("internal.memory.recent", "a", .{ .limit = @as(usize, 2) }, null, false);
    defer t.allocator.free(req);
    const reply = try s.call(owner, req);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    const items = reply.value.object.get("result").?.object.get("memories").?.array.items;
    try t.expectEqual(@as(usize, 2), items.len);
    try t.expectEqualStrings("3", items[0].object.get("memory_id").?.string);
    try t.expectEqualStrings("5", items[1].object.get("memory_id").?.string);
    const emb = items[1].object.get("embedding").?.object;
    try t.expectEqualStrings("caller", emb.get("space_id").?.string);
    try t.expectEqual(@as(usize, 2), emb.get("values").?.array.items.len);
}

const Timestamps = struct { created_at_us: u64, occurred_at_us: u64 };

fn peekTimestamps(owner: *Engine, memory_id: []const u8) !Timestamps {
    const req = try s.request("memory.peek", "a", .{ .memory_id = memory_id }, null, false);
    defer t.allocator.free(req);
    const reply = try s.call(owner, req);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    const res = reply.value.object.get("result").?.object;
    const aa = reply.arena.allocator();
    return .{
        .created_at_us = try u64Field(res, "created_at_us", aa),
        .occurred_at_us = try u64Field(res, "occurred_at_us", aa),
    };
}

fn checkLegacyExperienceRecordOccurred(layer: []const u8) !void {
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
        if (!std.mem.eql(u8, obj.get("kind").?.string, "experience_put")) continue;
        const recs = obj.get("records").?.array.items;
        for (recs) |*slot| _ = slot.object.swapRemove("occurred_at_us");
        const decoded = try @import("stored_experience.zig").decode(a, .{ .object = obj }, item.attachment);
        try t.expectEqual(@as(usize, 1), decoded.records.len);
        try t.expectEqual(decoded.records[0].created_at_us, decoded.records[0].occurred_at_us);
        return;
    }
    return error.TestUnexpectedResult;
}

fn expectHistoricalTimestamps(owner: *Engine, exp_created: u64, historical: u64, plain_created: u64) !void {
    const exp_ts = try peekTimestamps(owner, "30");
    try t.expectEqual(exp_created, exp_ts.created_at_us);
    try t.expectEqual(historical, exp_ts.occurred_at_us);
    const plain_ts = try peekTimestamps(owner, "31");
    try t.expectEqual(plain_created, plain_ts.created_at_us);
    try t.expectEqual(plain_created, plain_ts.occurred_at_us);
}

test "experience.put preserves historical occurred_at_us across memory.peek, WAL replay, and checkpoint recovery" {
    const historical: u64 = 1_680_000_000_000_000;
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    s.manual(owned.value.?);
    try s.callerPool(owned.value.?, 2);
    const exp_body = try s.request("experience.put", "a", .{
        .session = session_s1,
        .occurred_at_us = historical,
        .memories = &[_]TestMem{makeMem("30", "backfilled 2023 memory", &vec_a)},
    }, &try s.id(), false);
    defer t.allocator.free(exp_body);
    try s.committed(owned.value.?, exp_body);
    const plain_body = try putMemory("31", "standalone memory", &vec_b);
    defer t.allocator.free(plain_body);
    try s.committed(owned.value.?, plain_body);
    const exp_ts = try peekTimestamps(owned.value.?, "30");
    const plain_ts = try peekTimestamps(owned.value.?, "31");
    try t.expectEqual(historical, exp_ts.occurred_at_us);
    try t.expect(exp_ts.created_at_us > historical);
    try t.expectEqual(plain_ts.created_at_us, plain_ts.occurred_at_us);
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try checkLegacyExperienceRecordOccurred(layer);
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try expectHistoricalTimestamps(owned.value.?, exp_ts.created_at_us, historical, plain_ts.created_at_us);
    const snap = try @import("snapshots.zig").create(owned.value.?, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try expectHistoricalTimestamps(owned.value.?, exp_ts.created_at_us, historical, plain_ts.created_at_us);
}

fn expectPeekSession(owner: *Engine, memory_id: []const u8, want_kind: ?[]const u8, want_id: ?[]const u8) !void {
    const req = try s.request("memory.peek", "a", .{ .memory_id = memory_id }, null, false);
    defer t.allocator.free(req);
    const reply = try s.call(owner, req);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    const got = reply.value.object.get("result").?.object.get("session");
    if (want_kind) |kind| {
        const obj = got.?.object;
        try t.expectEqualStrings(kind, obj.get("kind").?.string);
        try t.expectEqualStrings(want_id.?, obj.get("id").?.string);
    } else try t.expect(got == null);
}

fn checkLegacyRecordSession(layer: []const u8) !void {
    const wal = try s.readFile(layer, "journal.v2");
    defer t.allocator.free(wal);
    const all = try s.frames(wal);
    defer t.allocator.free(all);
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    var saw_exp = false;
    var saw_put = false;
    for (all) |item| {
        if (item.attachment.len == 0) continue;
        const parsed = try json.parse(a, item.json);
        const obj = parsed.value.object.get("payload").?.object;
        const kind = obj.get("kind").?.string;
        if (std.mem.eql(u8, kind, "memory_put")) {
            try t.expect(std.mem.indexOf(u8, item.json, "\"session\"") == null);
            saw_put = true;
            continue;
        }
        if (!std.mem.eql(u8, kind, "experience_put")) continue;
        const recs = obj.get("records").?.array.items;
        for (recs) |*slot| _ = slot.object.swapRemove("session");
        const decoded = try @import("stored_experience.zig").decode(a, .{ .object = obj }, item.attachment);
        try t.expect(decoded.records[0].session == null);
        saw_exp = true;
    }
    try t.expect(saw_exp and saw_put);
}

test "experience.put keeps optional session across memory.peek, WAL replay, and checkpoint; memory.put omits it" {
    var root = try s.Root.create();
    defer root.deinit();
    var owned = try s.Owned.open(root.path);
    defer owned.close();
    s.manual(owned.value.?);
    try s.callerPool(owned.value.?, 2);
    const exp_body = try expPutBody(&try s.id(), &.{makeMem("32", "sessioned memory", &vec_a)}, 1);
    defer t.allocator.free(exp_body);
    try s.committed(owned.value.?, exp_body);
    const plain_body = try putMemory("33", "plain memory", &vec_b);
    defer t.allocator.free(plain_body);
    try s.committed(owned.value.?, plain_body);
    try expectPeekSession(owned.value.?, "32", "chat", "s1");
    try expectPeekSession(owned.value.?, "33", null, null);
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try checkLegacyRecordSession(layer);
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try expectPeekSession(owned.value.?, "32", "chat", "s1");
    try expectPeekSession(owned.value.?, "33", null, null);
    const snap = try @import("snapshots.zig").create(owned.value.?, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned = try s.Owned.open(root.path);
    s.manual(owned.value.?);
    try expectPeekSession(owned.value.?, "32", "chat", "s1");
    try expectPeekSession(owned.value.?, "33", null, null);
}
