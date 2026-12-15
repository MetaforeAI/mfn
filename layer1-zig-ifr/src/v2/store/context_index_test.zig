//! Stage 2B contextual vector (`v_ctx`) tests: f16 precision, stored format 2, delta, HNSW, wire RPC.
const std = @import("std");
const t = std.testing;
const model = @import("../record.zig");
const vectors = @import("../vectors.zig");
const quant = @import("../manifold/quant.zig");
const stored = @import("../owner/stored.zig");
const stored_exp = @import("../owner/stored_experience.zig");
const json = @import("../protocol/json.zig");
const output = @import("../protocol/output.zig");
const NearestContext = @import("../protocol/private.zig").NearestContext;
const Registry = @import("state.zig").Registry;
const Pool = @import("pool.zig").Pool;
const ctx_idx = @import("context_index.zig");
const s = @import("test_support.zig");
const os = @import("../owner/test_support.zig");
const Engine = @import("../owner/engine.zig").Engine;
const Session = @import("../protocol/payload.zig").Session;
const time = @import("../../platform/time.zig");

const Countdown = struct {
    remaining: *usize,
    pub fn passed(self: Countdown) bool {
        if (self.remaining.* == 0) return true;
        self.remaining.* -= 1;
        return false;
    }
};

fn refCosine(a: []const f32, b: []const f32) f64 {
    var dot: f64 = 0;
    var la: f64 = 0;
    var lb: f64 = 0;
    for (a, b) |x, y| {
        dot += @as(f64, x) * y;
        la += @as(f64, x) * x;
        lb += @as(f64, y) * y;
    }
    return std.math.clamp(dot / (@sqrt(la) * @sqrt(lb)), -1, 1);
}

fn fillRand(rand: std.Random, out: []f32) void {
    for (out) |*dst| dst.* = rand.float(f32) * 2 - 1;
}

fn makeCanonical(a: std.mem.Allocator, id: u64, seq: u64, primary: []const f32, ctx: ?model.Embedding, sess: ?Session, tags: []const []const u8) ![]u8 {
    var id_buf: [20]u8 = undefined;
    var rev_buf: [20]u8 = undefined;
    var op_buf: [36]u8 = undefined;
    const origin: model.ReceiptIdentity = .{
        .store_generation = "00000000-0000-4000-8000-000000000001",
        .writer_epoch = "00000000-0000-4000-8000-000000000002",
        .sequence = seq,
        .operation_id = try std.fmt.bufPrint(&op_buf, "0199dab0-0000-7000-8000-{x:0>12}", .{seq}),
    };
    const rec: model.Canonical = .{
        .format_version = 1,
        .content_revision = try std.fmt.bufPrint(&rev_buf, "{d}", .{seq}),
        .provenance = .{ .layer = 1, .receipt = origin },
        .memory = .{
            .memory_id = try std.fmt.bufPrint(&id_buf, "{d}", .{id}),
            .content = "context test record",
            .embedding = .{ .space_id = "pri", .values = primary },
            .tags = tags,
            .metadata = .{},
            .retention = .{ .pinned = false, .expires_at_us = null },
            .context_embedding = ctx,
        },
        .created_at_us = 123,
        .occurred_at_us = 123,
        .last_accessed_at_us = 123,
        .access_count = 0,
        .attention = .{ .activation = 1, .updated_at_us = 123, .half_life_us = 604_800_000_000 },
        .telemetry_receipt = origin,
        .session = sess,
    };
    return output.encode(a, rec, json.max_bytes);
}

fn putRec(reg: *Registry, id: u64, seq: u64, ctx_vals: ?[]const f32, space_id: []const u8, sess: ?Session, tags: []const []const u8) !void {
    const pri = [_]f32{ 1, 0 };
    const ctx: ?model.Embedding = if (ctx_vals) |vals| .{ .space_id = space_id, .values = vals } else null;
    const body = try makeCanonical(t.allocator, id, seq, &pri, ctx, sess, tags);
    defer t.allocator.free(body);
    var tx = try reg.begin(s.deadline());
    defer tx.deinit();
    try tx.preparePut("p", body);
    tx.apply();
}

fn setupPool(threshold: usize) !struct { reg: *Registry, pool: *Pool } {
    const reg = try Registry.create(t.allocator, 64 * 1024 * 1024);
    errdefer reg.deinit();
    try s.createPoolSpace(reg, "p", 10_000, .{ .id = "pri", .dimensions = 2, .mode = .caller });
    const pool = reg.pools.get("p").?;
    pool.context.threshold = threshold;
    return .{ .reg = reg, .pool = pool };
}

fn ask(space_id: []const u8, values: []const f32, limit: usize, tags: []const []const u8, lambda: f64) NearestContext {
    return .{ .embedding = .{ .space_id = space_id, .values = values }, .limit = limit, .minimum_score = -1, .tags = tags, .delta_lambda = lambda };
}

test "f16 unit round-trip preserves 1024-D cosine within 5e-4 and handles extreme scales" {
    var prng = std.Random.DefaultPrng.init(0x7001);
    var v: [1024]f32 = undefined;
    var q: [1024]f32 = undefined;
    var raw: [2048]u8 = undefined;
    var dec: [1024]f32 = undefined;
    fillRand(prng.random(), &v);
    fillRand(prng.random(), &q);
    try vectors.encodeF16Unit(t.allocator, &v, &raw);
    try quant.decodeF16Row(&raw, &dec);
    try t.expect(@abs(refCosine(&v, &dec) - 1.0) < 5e-4);
    try t.expect(@abs(refCosine(&q, &v) - refCosine(&q, &dec)) < 5e-4);
    var tiny_out: [4]u8 = undefined;
    var tiny_dec: [2]f32 = undefined;
    try vectors.encodeF16Unit(t.allocator, &.{ 3e-30, 4e-30 }, &tiny_out);
    try quant.decodeF16Row(&tiny_out, &tiny_dec);
    try t.expectApproxEqAbs(@as(f64, 1.0), refCosine(&.{ 0.6, 0.8 }, &tiny_dec), 5e-4);
    const big = [_]f32{ std.math.floatMax(f32), std.math.floatMax(f32) };
    try vectors.encodeF16Unit(t.allocator, &big, &tiny_out);
    try quant.decodeF16Row(&tiny_out, &tiny_dec);
    try t.expectApproxEqAbs(@as(f64, 1.0), refCosine(&.{ 1, 1 }, &tiny_dec), 5e-4);
}

test "stored format 2 omits null context_vector and round-trips f16 context_embedding" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const plain = @import("../owner/stored_test.zig").record("plain payload", &.{ 0.6, 0.8 });
    const plain_enc = try stored.encode(a, "p", plain);
    try t.expect(std.mem.indexOf(u8, plain_enc.json, "context_vector") == null);
    try t.expectEqual("plain payload".len + 8, plain_enc.attachment.len);
    const plain_canon = try output.encode(a, plain, json.max_bytes);
    try t.expect(std.mem.indexOf(u8, plain_canon, "context_embedding") == null);
    var with_ctx = plain;
    const ctx_vals = [_]f32{ 3.0, 4.0, 0.0, -5.0 };
    with_ctx.memory.context_embedding = .{ .space_id = "ctx-v1", .values = &ctx_vals };
    const enc = try stored.encode(a, "p", with_ctx);
    try t.expect(std.mem.indexOf(u8, enc.json, "\"context_vector\":{\"space_id\":\"ctx-v1\",\"dimensions\":4,\"encoding\":\"f16\"}") != null);
    try t.expectEqual("plain payload".len + 8 + 8, enc.attachment.len);
    const parsed = try json.parse(a, enc.json);
    const back = try stored.decode(a, parsed.value, enc.attachment);
    try t.expectEqualStrings("ctx-v1", back.record.memory.context_embedding.?.space_id);
    try t.expectApproxEqAbs(@as(f64, 1.0), refCosine(&ctx_vals, back.record.memory.context_embedding.?.values), 5e-4);
    try t.expectError(error.CorruptStorage, stored.decode(a, parsed.value, enc.attachment[0 .. enc.attachment.len - 1]));
    const longer = try std.mem.concat(a, u8, &.{ enc.attachment, "x" });
    try t.expectError(error.CorruptStorage, stored.decode(a, parsed.value, longer));
}

test "stored decode rejects corrupt f16 bytes and invalid context_vector headers" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    var rec = @import("../owner/stored_test.zig").record("abc", &.{ 1, 0 });
    rec.memory.context_embedding = .{ .space_id = "ctx", .values = &.{ 1, 0 } };
    const enc = try stored.encode(a, "p", rec);
    const parsed = try json.parse(a, enc.json);
    const base = enc.attachment.len - 4;
    for ([_][4]u8{ .{ 0, 0x7e, 0, 0 }, .{ 0, 0x7c, 0, 0 }, .{ 0, 0, 0, 0 } }) |bad| {
        const copy = try a.dupe(u8, enc.attachment);
        @memcpy(copy[base..], &bad);
        try t.expectError(error.CorruptStorage, stored.decode(a, parsed.value, copy));
    }
    const cv = &parsed.value.object.getPtr("record").?.object.getPtr("memory").?.object.getPtr("context_vector").?.object;
    try cv.put(a, "space_id", .{ .string = "bad\n" });
    try t.expectError(error.CorruptStorage, stored.decode(a, parsed.value, enc.attachment));
    try cv.put(a, "space_id", .{ .string = "ctx" });
    try cv.put(a, "dimensions", .{ .number_string = "0" });
    try t.expectError(error.CorruptStorage, stored.decode(a, parsed.value, enc.attachment));
    try cv.put(a, "dimensions", .{ .number_string = "8193" });
    try t.expectError(error.CorruptStorage, stored.decode(a, parsed.value, enc.attachment));
}

test "stored_experience codec handles mixed context vectors and rejects bad attachment lengths" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const r0 = @import("../owner/stored_test.zig").record("first item", &.{ 1, 0 });
    var r1 = @import("../owner/stored_test.zig").record("second item", &.{ 0, 1 });
    r1.memory.memory_id = "43";
    r1.memory.context_embedding = .{ .space_id = "ctx", .values = &.{ 0.6, 0.8, 0 } };
    const exp: @import("../owner/effect.zig").ExperiencePut = .{
        .pool_id = "p",
        .pool_incarnation = 1,
        .experience_id = "exp-1",
        .operation_id = "0199dab0-0000-7000-8000-000000000007",
        .session = .{ .kind = .chat, .id = "s1" },
        .occurred_at_us = 123,
        .session_head = 1,
        .outbox_seq = 1,
        .previous = &.{},
        .records = &.{ r0, r1 },
    };
    const enc = try stored_exp.encode(a, exp);
    const parsed = try json.parse(a, enc.json);
    const back = try stored_exp.decode(a, parsed.value, enc.attachment);
    try t.expect(back.records[0].memory.context_embedding == null);
    try t.expectApproxEqAbs(@as(f64, 1.0), refCosine(&.{ 0.6, 0.8, 0 }, back.records[1].memory.context_embedding.?.values), 5e-4);
    try t.expectError(error.CorruptStorage, stored_exp.decode(a, parsed.value, enc.attachment[0 .. enc.attachment.len - 1]));
    const longer = try std.mem.concat(a, u8, &.{ enc.attachment, "z" });
    try t.expectError(error.CorruptStorage, stored_exp.decode(a, parsed.value, longer));
}

test "empty context index returns ok empty, locks space on first put, and validates delta_lambda" {
    const fx = try setupPool(32);
    defer fx.reg.deinit();
    try putRec(fx.reg, 1, 1, null, "ctx", null, &.{"kept"});
    try t.expect(fx.pool.context.space_id == null and fx.pool.context.rows.count() == 0 and fx.pool.context.graph == null);
    const empty = try fx.reg.nearestContext("p", ask("any-space", &.{ 1, 0, 0 }, 5, &.{}, 0), s.deadline());
    try t.expectEqual(@as(usize, 0), empty.count);
    try t.expectEqual(@as(usize, 0), empty.records_examined);
    try putRec(fx.reg, 2, 2, &.{ 1, 0, 0 }, "ctx-a", null, &.{"kept"});
    try t.expectError(error.InvalidVector, fx.reg.nearestContext("p", ask("ctx-b", &.{ 1, 0, 0 }, 5, &.{}, 0), s.deadline()));
    try t.expectError(error.InvalidVector, fx.reg.nearestContext("p", ask("ctx-a", &.{ 1, 0 }, 5, &.{}, 0), s.deadline()));
    try t.expectError(error.InvalidVector, putRec(fx.reg, 3, 3, &.{ 1, 0, 0 }, "ctx-b", null, &.{"kept"}));
    try t.expectError(error.InvalidVector, putRec(fx.reg, 3, 4, &.{ 1, 0 }, "ctx-a", null, &.{"kept"}));
    for ([_]f64{ -0.1, 1.1, std.math.nan(f64), std.math.inf(f64) }) |bad| {
        try t.expectError(error.InvalidSearch, ask("ctx-a", &.{ 1, 0, 0 }, 5, &.{}, bad).validate());
    }
}

test "prev_in_session with delta_lambda boosts orthogonal novel component and handles deleted prev" {
    const fx = try setupPool(64);
    defer fx.reg.deinit();
    const sess: Session = .{ .kind = .chat, .id = "s-delta" };
    // Turn 1: pure topic A [1, 0, 0]. Turn 2: repeated A + novel B [0.9, 0.436, 0]. Turn 3: pure A [1, 0, 0].
    try putRec(fx.reg, 1, 1, &.{ 1.0, 0.0, 0.0 }, "ctx", sess, &.{"kept"});
    try putRec(fx.reg, 2, 2, &.{ 0.9, 0.436, 0.0 }, "ctx", sess, &.{"kept"});
    try putRec(fx.reg, 3, 3, &.{ 1.0, 0.0, 0.0 }, "ctx", .{ .kind = .chat, .id = "other" }, &.{"kept"});
    // Re-putting id=2 keeps prev_in_session[2] == 1 (no self-loop).
    try putRec(fx.reg, 2, 4, &.{ 0.9, 0.436, 0.0 }, "ctx", sess, &.{"kept"});
    try t.expectEqual(@as(?u64, 1), fx.pool.context.prev_in_session.get(2));
    const q_novel = [_]f32{ 0.0, 1.0, 0.0 };
    const raw = try fx.reg.nearestContext("p", ask("ctx", &q_novel, 3, &.{}, 0.0), s.deadline());
    const delta = try fx.reg.nearestContext("p", ask("ctx", &q_novel, 3, &.{}, 0.5), s.deadline());
    try t.expectEqual(@as(u64, 2), raw.hits[0].memory_id);
    try t.expectEqual(@as(u64, 2), delta.hits[0].memory_id);
    try t.expect(delta.hits[0].score > raw.hits[0].score + 0.15);
    // Identical repeated turn with lambda=1.0 stays finite (no NaN).
    try putRec(fx.reg, 4, 5, &.{ 1.0, 0.0, 0.0 }, "ctx", .{ .kind = .chat, .id = "other" }, &.{"kept"});
    const full = try fx.reg.nearestContext("p", ask("ctx", &.{ 1.0, 0.0, 0.0 }, 4, &.{}, 1.0), s.deadline());
    for (full.hits[0..full.count]) |h| try t.expect(std.math.isFinite(h.score));
    // Deleting prev (id=1) makes id=2 fall back cleanly to raw curr.
    try s.remove(fx.reg, "p", 1);
    const after_del = try fx.reg.nearestContext("p", ask("ctx", &q_novel, 3, &.{}, 0.5), s.deadline());
    try t.expectApproxEqAbs(raw.hits[0].score, after_del.hits[0].score, 1e-12);
}

test "HNSW promotion, compaction, drop, tag filter, OOM fallback, deadline, and wide heap scratch" {
    const fx = try setupPool(32);
    defer fx.reg.deinit();
    var prng = std.Random.DefaultPrng.init(0x7002);
    var v: [64]f32 = undefined;
    for (1..33) |id| {
        fillRand(prng.random(), &v);
        try putRec(fx.reg, id, id, &v, "ctx64", null, if (id <= 4) &.{"vip"} else &.{"kept"});
    }
    try t.expect(fx.pool.context.graph == null and !fx.pool.context.ready());
    for (33..81) |id| {
        fillRand(prng.random(), &v);
        try putRec(fx.reg, id, id, &v, "ctx64", null, &.{"kept"});
    }
    try t.expect(fx.pool.context.ready() and fx.pool.context.graph.?.len() == 80);
    const idx = try fx.reg.nearestContext("p", ask("ctx64", &v, 5, &.{}, 0), s.deadline());
    try t.expect(idx.records_examined == 64 and idx.hits[0].memory_id == 80);
    const tagged = try fx.reg.nearestContext("p", ask("ctx64", &v, 10, &.{"vip"}, 0), s.deadline());
    try t.expectEqual(@as(usize, 4), tagged.count);
    try t.expectEqual(@as(usize, 80), tagged.records_examined);
    var rem: usize = 0;
    try t.expectError(error.Deadline, ctx_idx.nearestContext(fx.reg, "p", ask("ctx64", &v, 5, &.{}, 0), s.deadline(), time.micros(), Countdown{ .remaining = &rem }));
    const saved_limit = fx.reg.budget.limit;
    fx.reg.budget.limit = fx.reg.budget.used.load(.acquire);
    const fb = try fx.reg.nearestContext("p", ask("ctx64", &v, 5, &.{}, 0), s.deadline());
    try t.expect(fb.records_examined == 80 and fb.hits[0].memory_id == 80);
    fx.reg.budget.limit = saved_limit;
    for (1..21) |id| try s.remove(fx.reg, "p", id);
    try t.expect(fx.pool.context.dead_count == 0 and fx.pool.context.graph.?.len() == 60);
    for (21..66) |id| try s.remove(fx.reg, "p", id);
    try t.expect(fx.pool.context.graph == null and !fx.pool.context.degraded);
}

test "context index handles dim > 1024 heap scratch path without budget leaks" {
    const fx = try setupPool(32);
    defer fx.reg.deinit();
    var wide_a: [1200]f32 = @splat(0);
    var wide_b: [1200]f32 = @splat(0);
    wide_a[0] = 1.0;
    wide_b[0] = 0.6;
    wide_b[1199] = 0.8;
    const sess: Session = .{ .kind = .room, .id = "wide" };
    try putRec(fx.reg, 1, 1, &wide_a, "w1200", sess, &.{"kept"});
    try putRec(fx.reg, 2, 2, &wide_b, "w1200", sess, &.{"kept"});
    const res = try fx.reg.nearestContext("p", ask("w1200", &wide_b, 2, &.{}, 0.5), s.deadline());
    try t.expectEqual(@as(usize, 2), res.count);
    try t.expectEqual(@as(u64, 2), res.hits[0].memory_id);
}

test "wire internal.memory.nearest_context survives experience.put, snapshot, and restart" {
    var root = try os.Root.create();
    defer root.deinit();
    var owned = try os.Owned.open(root.path);
    defer owned.close();
    os.manual(owned.value.?);
    try os.callerPool(owned.value.?, 2);
    const e1 = try os.request("experience.put", "a", .{
        .session = .{ .kind = "chat", .id = "s1" },
        .occurred_at_us = @as(u64, 1792200000000000),
        .memories = &.{
            .{ .memory_id = "1", .content = "turn one", .embedding = .{ .space_id = "caller", .values = &[_]f32{ 1, 0 } }, .context_embedding = .{ .space_id = "ctx", .values = &[_]f32{ 1, 0, 0 } } },
            .{ .memory_id = "2", .content = "plain", .embedding = .{ .space_id = "caller", .values = &[_]f32{ 0, 1 } } },
        },
    }, &try os.id(), false);
    defer t.allocator.free(e1);
    try os.committed(owned.value.?, e1);
    const e2 = try os.request("experience.put", "a", .{
        .session = .{ .kind = "chat", .id = "s1" },
        .occurred_at_us = @as(u64, 1792200000001000),
        .memories = &.{
            .{ .memory_id = "3", .content = "turn two", .embedding = .{ .space_id = "caller", .values = &[_]f32{ 1, 0 } }, .context_embedding = .{ .space_id = "ctx", .values = &[_]f32{ 0.9, 0.436, 0 } } },
        },
    }, &try os.id(), false);
    defer t.allocator.free(e2);
    try os.committed(owned.value.?, e2);
    const snap = try @import("../owner/snapshots.zig").create(owned.value.?, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    snap.deinit();
    owned.close();
    owned = try os.Owned.open(root.path);
    os.manual(owned.value.?);
    try checkWireQueries(owned.value.?);
    try checkWireCapabilitiesAndRefusals(owned.value.?);
}

fn checkWireQueries(owner: *Engine) !void {
    const q = try os.request("internal.memory.nearest_context", "a", .{
        .embedding = .{ .space_id = "ctx", .values = &[_]f32{ 0, 1, 0 } },
        .limit = @as(usize, 5),
        .minimum_score = @as(f64, -1),
        .delta_lambda = @as(f64, 0.5),
    }, null, false);
    defer t.allocator.free(q);
    const reply = try os.call(owner, q);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    const res = reply.value.object.get("result").?.object;
    const hits = res.get("hits").?.array.items;
    try t.expectEqual(@as(usize, 2), hits.len);
    try t.expectEqualStrings("3", hits[0].object.get("memory_id").?.string);
    try t.expectEqualStrings("2", res.get("records_examined").?.number_string);
    const score = try std.fmt.parseFloat(f64, hits[0].object.get("score").?.number_string);
    try t.expect(score > 0.65);
    const peek = try os.request("memory.peek", "a", .{ .memory_id = "2" }, null, false);
    defer t.allocator.free(peek);
    const peek_reply = try owner.execute(t.allocator, peek, time.nanoTimestamp());
    defer t.allocator.free(peek_reply.bytes);
    try t.expect(std.mem.indexOf(u8, peek_reply.bytes, "context_embedding") == null);
}

fn checkWireCapabilitiesAndRefusals(owner: *Engine) !void {
    const h = try os.request("health.get", null, @import("../protocol/payload.zig").Empty{}, null, false);
    defer t.allocator.free(h);
    const hr = try os.call(owner, h);
    defer hr.deinit();
    var found = false;
    for (hr.value.object.get("result").?.object.get("internal_capabilities").?.array.items) |n| {
        if (std.mem.eql(u8, n.string, "internal.memory.nearest_context")) found = true;
    }
    try t.expect(found);
    for (hr.value.object.get("result").?.object.get("capabilities").?.array.items) |n| {
        try t.expect(!std.mem.eql(u8, n.string, "internal.memory.nearest_context"));
    }
    const good = .{ .space_id = "ctx", .values = &[_]f32{ 1, 0, 0 } };
    try expectRefused(owner, "invalid_request", "a", .{ .embedding = good, .limit = @as(usize, 2), .extra = true }, null);
    try expectRefused(owner, "invalid_request", null, .{ .embedding = good, .limit = @as(usize, 2) }, null);
    try expectRefused(owner, "invalid_request", "a", .{ .embedding = good, .limit = @as(usize, 2) }, &try os.id());
    try expectRefused(owner, "invalid_request", "a", .{ .embedding = good, .limit = @as(usize, 2), .delta_lambda = @as(f64, 1.5) }, null);
    try expectRefused(owner, "not_found", "missing", .{ .embedding = good, .limit = @as(usize, 2) }, null);
    const conflict = try os.request("memory.put", "a", .{ .memory_id = "1", .content = "turn one", .embedding = .{ .space_id = "caller", .values = &[_]f32{ 1, 0 } }, .context_embedding = .{ .space_id = "ctx", .values = &[_]f32{ 0, 1, 0 } } }, &try os.id(), false);
    defer t.allocator.free(conflict);
    const cr = try os.call(owner, conflict);
    defer cr.deinit();
    try t.expectEqualStrings("conflict", cr.value.object.get("error").?.object.get("code").?.string);
}

fn expectRefused(owner: *Engine, code: []const u8, pool_id: ?[]const u8, payload: anytype, op_id: ?[]const u8) !void {
    const body = try os.request("internal.memory.nearest_context", pool_id, payload, op_id, false);
    defer t.allocator.free(body);
    const reply = try os.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings(code, reply.value.object.get("error").?.object.get("code").?.string);
}
