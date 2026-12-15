//! Store-level and owner wire-path tests for hybrid lexical + identifier recall.
const std = @import("std");
const t = std.testing;
const Registry = @import("state.zig").Registry;
const Lexical = @import("../protocol/private.zig").Lexical;
const Retention = @import("../record.zig").Retention;
const lex = @import("lexical.zig");
const s = @import("test_support.zig");
const os = @import("../owner/test_support.zig");
const Engine = @import("../owner/engine.zig").Engine;

const plain: Retention = .{ .pinned = false, .expires_at_us = null };

fn putShaped(registry: *Registry, id: u64, content: []const u8, shape: s.Shape) !void {
    const body = try s.canonicalShaped(t.allocator, id, content, id, "fixture", &.{ 0.6, 0.8 }, shape);
    defer t.allocator.free(body);
    var tx = try registry.begin(s.deadline());
    defer tx.deinit();
    try tx.preparePut("p", body);
    tx.apply();
}

fn ask(query: []const u8, limit: usize) Lexical {
    return .{ .query = query, .limit = limit };
}

test "exact hits are separated from lexical hits, respect tags and expiry, and deduplicate" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 32);
    try putShaped(r, 1, "turn_union.rs exact note", .{ .tags = &.{"code"} });
    try putShaped(r, 2, "turn_union.rs exact note", .{ .retention = .{ .pinned = false, .expires_at_us = 1 }, .tags = &.{"code"} });
    try putShaped(r, 3, "turn_union.rs exact note", .{ .tags = &.{"other"} });
    try putShaped(r, 4, "investigate turn_union.rs failure today", .{ .tags = &.{"code"} });
    for (5..21) |i| {
        var buf: [48]u8 = undefined;
        try putShaped(r, i, try std.fmt.bufPrint(&buf, "unrelated filler memory entry {d}", .{i}), .{ .tags = &.{"code"} });
    }
    var q = ask("turn_union.rs exact note", 10);
    q.tags = &.{"code"};
    const found = try r.lexical(t.allocator, "p", q, s.deadline());
    try t.expectEqual(@as(usize, 1), found.exact.count);
    try t.expectEqual(@as(u64, 1), found.exact.hits[0].memory_id);
    try t.expectApproxEqAbs(@as(f64, 1.0), found.exact.hits[0].score, 1e-12);
    // Record 4 matches turn_union.rs via Gate 1; record 1 is not duplicated in lexical hits.
    try t.expectEqual(@as(usize, 1), found.lexical.count);
    try t.expectEqual(@as(u64, 4), found.lexical.hits[0].memory_id);
    try t.expectEqual(@as(u32, 1), found.lexical.hits[0].id_matches);
}

test "gate 1 fires for discriminative identifiers and rejects shared boilerplate ids" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 32);
    for (1..7) |i| {
        var buf: [96]u8 = undefined;
        const extra = if (i == 2) "src/v2/turn_union.rs" else "filler";
        const text = try std.fmt.bufPrint(&buf, "common_boilerplate.rs record {d} {s} 1st 2023", .{ i, extra });
        try putShaped(r, i, text, .{});
    }
    const id_hit = try r.lexical(t.allocator, "p", ask("where is src/v2/turn_union.rs", 5), s.deadline());
    try t.expectEqual(@as(usize, 1), id_hit.lexical.count);
    try t.expectEqual(@as(u64, 2), id_hit.lexical.hits[0].memory_id);
    const want_id_score = lex.idf(1, 6) * 2.5;
    try t.expectApproxEqAbs(@max(id_hit.lexical.hits[0].bm25, want_id_score), id_hit.lexical.hits[0].score, 1e-12);
    // Shared boilerplate across all 6 records (df == live_count) must not fire Gate 1.
    const shared = try r.lexical(t.allocator, "p", ask("common_boilerplate.rs", 5), s.deadline());
    try t.expectEqual(@as(usize, 0), shared.lexical.count);
    // Non-ID ordinals/years must not fire Gate 1.
    const ordinal = try r.lexical(t.allocator, "p", ask("1st 2023", 5), s.deadline());
    try t.expectEqual(@as(usize, 0), ordinal.lexical.count);
}

test "gate 2 matches exact BM25 and OOV-IDF coverage reference and enforces term_matches >= 2" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 64);
    try putShaped(r, 1, "quartz falcon ledger compact", .{});
    for (2..31) |i| {
        var buf: [64]u8 = undefined;
        const text = try std.fmt.bufPrint(&buf, "ordinary filler document number {d}", .{i});
        try putShaped(r, i, text, .{});
    }
    // Default thresholds (min_bm25=7.5, min_coverage=0.55): 3 rare words (~9.87) pass, 2 (~6.58) wait for explicit min_bm25.
    const found = try r.lexical(t.allocator, "p", ask("quartz falcon ledger", 5), s.deadline());
    try t.expectEqual(@as(usize, 1), found.lexical.count);
    const hit = found.lexical.hits[0];
    try t.expectEqual(@as(u64, 1), hit.memory_id);
    try t.expectEqual(@as(u32, 0), hit.id_matches);
    try t.expectEqual(@as(u32, 3), hit.term_matches);
    try t.expectApproxEqAbs(@as(f64, 1.0), hit.coverage, 1e-12);
    const avgdl = @as(f64, @floatFromInt(r.pools.get("p").?.lexical.total_tokens)) / 30.0;
    const expected_bm25 = 3.0 * lex.bm25Term(1, 4, avgdl, lex.idf(1, 30));
    try t.expectApproxEqAbs(expected_bm25, hit.bm25, 1e-12);
    // Two rare words (~6.58) fail default min_bm25=7.5 but pass explicit min_bm25=4.0.
    try t.expectEqual(@as(usize, 0), (try r.lexical(t.allocator, "p", ask("quartz falcon", 5), s.deadline())).lexical.count);
    var explicit = ask("quartz falcon", 5);
    explicit.min_bm25 = 4.0;
    try t.expectEqual(@as(usize, 1), (try r.lexical(t.allocator, "p", explicit, s.deadline())).lexical.count);
    // Two OOV words drag coverage (~0.52) below default 0.55, but explicit min_coverage=0.40 accepts.
    try t.expectEqual(@as(usize, 0), (try r.lexical(t.allocator, "p", ask("quartz falcon ledger zyx1 wvu2", 5), s.deadline())).lexical.count);
    var relaxed = ask("quartz falcon ledger zyx1 wvu2", 5);
    relaxed.min_coverage = 0.40;
    try t.expectEqual(@as(usize, 1), (try r.lexical(t.allocator, "p", relaxed, s.deadline())).lexical.count);
    // Single matching word cannot pass Gate 2 even with min_bm25=0, min_coverage=0.
    var loose = ask("quartz", 5);
    loose.min_bm25 = 0.0;
    loose.min_coverage = 0.0;
    try t.expectEqual(@as(usize, 0), (try r.lexical(t.allocator, "p", loose, s.deadline())).lexical.count);
}

test "tie-breaking orders by score desc, salience desc, then memory_id asc" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 32);
    try putShaped(r, 5, "alpha_key delta", .{});
    try putShaped(r, 2, "alpha_key delta", .{ .retention = .{ .pinned = true, .expires_at_us = null } });
    try putShaped(r, 4, "alpha_key delta", .{});
    for (10..26) |i| {
        var buf: [48]u8 = undefined;
        try putShaped(r, i, try std.fmt.bufPrint(&buf, "unrelated noise {d}", .{i}), .{});
    }
    const found = try r.lexical(t.allocator, "p", ask("alpha_key", 10), s.deadline());
    try t.expectEqual(@as(usize, 3), found.lexical.count);
    try t.expectEqual(@as(u64, 2), found.lexical.hits[0].memory_id);
    try t.expectEqual(@as(u64, 4), found.lexical.hits[1].memory_id);
    try t.expectEqual(@as(u64, 5), found.lexical.hits[2].memory_id);
}

test "delete, replace, and aborted prepare release postings and budget cleanly" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 32);
    try putShaped(r, 1, "sole_token.rs alpha beta", .{});
    try putShaped(r, 2, "other_doc gamma delta", .{});
    // Replace id=1 with new content keeping sole_token.rs (df==1 -> removed then re-inserted).
    try putShaped(r, 1, "sole_token.rs epsilon zeta", .{});
    const after_replace = try r.lexical(t.allocator, "p", ask("sole_token.rs", 5), s.deadline());
    try t.expectEqual(@as(usize, 1), after_replace.lexical.count);
    try t.expect(r.pools.get("p").?.lexical.postings.get("alpha") == null);
    // Aborted prepare must not alter index or leak budget.
    const before_abort = (try r.stats(s.deadline())).charged_bytes;
    {
        const body = try s.canonical(t.allocator, 3, "aborted_token.rs temp", 3);
        defer t.allocator.free(body);
        var tx = try r.begin(s.deadline());
        defer tx.deinit();
        try tx.preparePut("p", body);
    }
    try t.expect(r.pools.get("p").?.lexical.postings.get("id:aborted_token.rs") == null);
    try t.expect(before_abort <= (try r.stats(s.deadline())).charged_bytes + 512);
    // Deleting all records frees every posting list and resets total_tokens to 0.
    try s.remove(r, "p", 1);
    try s.remove(r, "p", 2);
    const pool = r.pools.get("p").?;
    try t.expectEqual(@as(usize, 0), pool.lexical.postings.count());
    try t.expectEqual(@as(u64, 0), pool.lexical.total_tokens);
}

const Countdown = struct {
    remaining: *usize,
    pub fn passed(self: Countdown) bool {
        if (self.remaining.* == 0) return true;
        self.remaining.* -= 1;
        return false;
    }
};

test "deadline mid-scan returns error.Deadline and reads never mutate record state" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 512);
    for (1..151) |i| {
        var buf: [64]u8 = undefined;
        try putShaped(r, i, try std.fmt.bufPrint(&buf, "sharedword alpha_common record {d}", .{i}), .{});
    }
    const now = @import("../../platform/time.zig").micros();
    var remaining: usize = 2;
    try t.expectError(error.Deadline, lex.scan(r, t.allocator, "p", ask("sharedword alpha_common", 10), s.deadline(), now, Countdown{ .remaining = &remaining }));
    const past = @import("../../platform/time.zig").nanoTimestamp() - 1;
    try t.expectError(error.Deadline, r.lexical(t.allocator, "p", ask("sharedword", 10), past));
    const before = try r.stats(s.deadline());
    const view = (try s.get(r, "p", 1, s.deadline())).?;
    defer view.deinit();
    const snap = view.snapshot();
    _ = try r.lexical(t.allocator, "p", ask("sharedword alpha_common", 5), s.deadline());
    const after = try r.stats(s.deadline());
    try t.expectEqual(before.charged_bytes, after.charged_bytes);
    try t.expectEqual(before.searches + 1, after.searches);
    const again = (try s.get(r, "p", 1, s.deadline())).?;
    defer again.deinit();
    try t.expectEqualDeep(snap.attention, again.snapshot().attention);
    try t.expectEqual(snap.access_count, again.snapshot().access_count);
}

fn wirePut(owner: *Engine, id: []const u8, content: []const u8) !void {
    const emb = .{ .space_id = "probe", .values = &[_]f32{ 1, 0, 0 } };
    const body = try os.request("memory.put", "a", .{ .memory_id = id, .content = content, .embedding = emb }, &try os.id(), false);
    defer t.allocator.free(body);
    try os.committed(owner, body);
}

fn wireRefused(owner: *Engine, expected: []const u8, pool_id: ?[]const u8, payload: anytype, op_id: ?[]const u8) !void {
    const body = try os.request("internal.memory.lexical", pool_id, payload, op_id, false);
    defer t.allocator.free(body);
    const reply = try os.call(owner, body);
    defer reply.deinit();
    try t.expect(reply.value.object.get("result") == null);
    try t.expectEqualStrings(expected, reply.value.object.get("error").?.object.get("code").?.string);
}

fn openStocked(path: []const u8) !*Engine {
    const owner = try Engine.open(t.allocator, path);
    errdefer os.stop(owner);
    os.manual(owner);
    const space = .{ .id = "probe", .dimensions = @as(usize, 3), .mode = "caller" };
    const mk = try os.request("pool.put", "a", .{ .capacity = @as(usize, 16), .vector_space = space }, &try os.id(), false);
    defer t.allocator.free(mk);
    try os.committed(owner, mk);
    try wirePut(owner, "1001", "src/v2/turn_union.rs");
    try wirePut(owner, "1002", "fix bug in src/v2/turn_union.rs handler");
    for (1003..1011) |id| {
        var id_buf: [8]u8 = undefined;
        var text_buf: [48]u8 = undefined;
        try wirePut(owner, try std.fmt.bufPrint(&id_buf, "{d}", .{id}), try std.fmt.bufPrint(&text_buf, "ordinary filler note {d}", .{id}));
    }
    return owner;
}

fn verifyWireReply(owner: *Engine) !void {
    const body = try os.request("internal.memory.lexical", "a", .{ .query = "src/v2/turn_union.rs", .limit = @as(usize, 5) }, null, false);
    defer t.allocator.free(body);
    const reply = try os.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    const res = reply.value.object.get("result").?.object;
    const exact = res.get("exact_hits").?.array.items;
    const hits = res.get("hits").?.array.items;
    try t.expectEqual(@as(usize, 1), exact.len);
    try t.expectEqualStrings("1001", exact[0].object.get("memory_id").?.string);
    try t.expectEqual(@as(usize, 1), hits.len);
    try t.expectEqualStrings("1002", hits[0].object.get("memory_id").?.string);
    try t.expect(hits[0].object.get("bm25") != null);
    try t.expect(hits[0].object.get("coverage") != null);
    try t.expectEqualStrings("1", hits[0].object.get("id_matches").?.number_string);
    try t.expect(hits[0].object.get("term_matches") != null);
    try t.expect(res.get("records_examined") != null);
}

test "internal.memory.lexical wire contract, capability advertisement, validation, and recovery" {
    var root = try os.Root.create();
    defer root.deinit();
    {
        const owner = try openStocked(root.path);
        defer os.stop(owner);
        try verifyWireReply(owner);
        try wireRefused(owner, "invalid_request", "a", .{ .query = "ok", .limit = @as(usize, 5), .extra = true }, null);
        try wireRefused(owner, "invalid_request", "a", .{ .query = "", .limit = @as(usize, 5) }, null);
        var too_long: [8193]u8 = @splat('q');
        try wireRefused(owner, "invalid_request", "a", .{ .query = too_long[0..], .limit = @as(usize, 5) }, null);
        try wireRefused(owner, "invalid_request", "a", .{ .query = "ok", .limit = @as(usize, 0) }, null);
        try wireRefused(owner, "invalid_request", "a", .{ .query = "ok", .limit = @as(usize, 101) }, null);
        try wireRefused(owner, "invalid_request", "a", .{ .query = "ok", .limit = @as(usize, 5), .min_bm25 = @as(f64, -1.0) }, null);
        try wireRefused(owner, "invalid_request", "a", .{ .query = "ok", .limit = @as(usize, 5), .min_coverage = @as(f64, 1.5) }, null);
        try wireRefused(owner, "invalid_request", null, .{ .query = "ok", .limit = @as(usize, 5) }, null);
        try wireRefused(owner, "invalid_request", "a", .{ .query = "ok", .limit = @as(usize, 5) }, &try os.id());
        try wireRefused(owner, "not_found", "missing", .{ .query = "ok", .limit = @as(usize, 5) }, null);
        try checkCapabilities(owner);
    }
    // Reopen from WAL: derived lexical index must rebuild deterministically.
    const reopened = try Engine.open(t.allocator, root.path);
    defer os.stop(reopened);
    try verifyWireReply(reopened);
}

fn checkCapabilities(owner: *Engine) !void {
    const req = try os.request("health.get", null, @import("../protocol/payload.zig").Empty{}, null, false);
    defer t.allocator.free(req);
    const reply = try os.call(owner, req);
    defer reply.deinit();
    const res = reply.value.object.get("result").?.object;
    var has_lexical = false;
    var has_search = false;
    for (res.get("internal_capabilities").?.array.items) |name| {
        if (std.mem.eql(u8, name.string, "internal.memory.lexical")) has_lexical = true;
        if (std.mem.eql(u8, name.string, "internal.memory.search")) has_search = true;
    }
    try t.expect(has_lexical);
    try t.expect(has_search);
    for (res.get("capabilities").?.array.items) |name| try t.expect(!std.mem.eql(u8, name.string, "internal.memory.lexical"));
}

test "experience batch indexes shared terms, handles sole-posting replacement, and aborts cleanly" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 32);
    try putShaped(r, 1, "sole_exp.rs sharedword one", .{});
    const b1 = try s.canonical(t.allocator, 1, "sole_exp.rs batchword first", 2);
    defer t.allocator.free(b1);
    const b2 = try s.canonical(t.allocator, 2, "batchword second alpha_two", 3);
    defer t.allocator.free(b2);
    const b3 = try s.canonical(t.allocator, 3, "batchword third beta_three", 4);
    defer t.allocator.free(b3);
    const b4 = try s.canonical(t.allocator, 4, "batchword fourth gamma_four", 5);
    defer t.allocator.free(b4);
    const sess: @import("../protocol/payload.zig").Session = .{ .kind = .chat, .id = "s1" };
    const occ: @import("occurrence.zig").Occurrence = .{ .session_seq = 1, .outbox_seq = 1, .experience_id = "e1", .operation_id = "0199dab0-0000-7000-8000-000000000001", .occurred_at_us = 100, .memory_ids = &.{ "1", "2", "3", "4" }, .previous = &.{} };
    const ob: @import("outbox.zig").Entry = .{ .outbox_seq = 1, .pool_id = "p", .pool_incarnation = 1, .experience_id = "e1", .operation_id = occ.operation_id, .session = sess, .session_head = 1, .occurred_at_us = 100, .memory_ids = occ.memory_ids, .previous = &.{} };
    {
        var tx = try r.begin(s.deadline());
        defer tx.deinit();
        try tx.prepareExperience("p", &.{ b1, b2, b3, b4 }, sess, occ, ob);
    }
    try t.expect(r.pools.get("p").?.lexical.postings.get("batchword") == null);
    {
        var tx = try r.begin(s.deadline());
        defer tx.deinit();
        try tx.prepareExperience("p", &.{ b1, b2, b3, b4 }, sess, occ, ob);
        tx.apply();
    }
    try t.expectEqual(@as(usize, 4), r.pools.get("p").?.lexical.postings.get("batchword").?.items.len);
    const hit = try r.lexical(t.allocator, "p", ask("alpha_two", 5), s.deadline());
    try t.expectEqual(@as(usize, 1), hit.lexical.count);
    try t.expectEqual(@as(u64, 2), hit.lexical.hits[0].memory_id);
}

test "gate 2 strong-BM25 clause admits bm25 >= 10 with coverage >= 0.25, enforces boundaries, and honors raised min_bm25" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 64);
    try putShaped(r, 1, "cobalt orchid zenith beacon", .{});
    for (2..51) |i| {
        var buf: [64]u8 = undefined;
        try putShaped(r, i, try std.fmt.bufPrint(&buf, "ordinary filler document number {d}", .{i}), .{});
    }
    // 3 rare matches (~11.51 BM25) + 5 OOV words -> coverage ~0.31 (< 0.55 default, >= 0.25 strong floor): passes.
    const pass = try r.lexical(t.allocator, "p", ask("cobalt orchid zenith florb glimp snark quuxx zynth", 5), s.deadline());
    try t.expectEqual(@as(usize, 1), pass.lexical.count);
    try t.expectEqual(@as(u64, 1), pass.lexical.hits[0].memory_id);
    try t.expect(pass.lexical.hits[0].bm25 >= 10.0);
    try t.expect(pass.lexical.hits[0].coverage >= 0.25 and pass.lexical.hits[0].coverage < 0.55);
    // 3 rare matches (~11.51 BM25) + 8 OOV words -> coverage ~0.22 (< 0.25): rejected.
    const low_cov = try r.lexical(t.allocator, "p", ask("cobalt orchid zenith florb glimp snark quuxx zynth blext drovn krelm", 5), s.deadline());
    try t.expectEqual(@as(usize, 0), low_cov.lexical.count);
    // 2 rare matches (~7.67 BM25, < 10.0) + 2 OOV words -> coverage ~0.43 (< 0.55, >= 0.25): rejected.
    const low_bm25 = try r.lexical(t.allocator, "p", ask("cobalt orchid florb glimp", 5), s.deadline());
    try t.expectEqual(@as(usize, 0), low_bm25.lexical.count);
    // Caller-raised min_bm25 above 10.0 is still honored by gate2_strong.
    var strict = ask("cobalt orchid zenith florb glimp snark quuxx zynth", 5);
    strict.min_bm25 = 50.0;
    try t.expectEqual(@as(usize, 0), (try r.lexical(t.allocator, "p", strict, s.deadline())).lexical.count);
    strict.min_bm25 = 12.0;
    try t.expectEqual(@as(usize, 0), (try r.lexical(t.allocator, "p", strict, s.deadline())).lexical.count);
}

test "lexical recall matches inflected queries via normalized ASCII word stems and cleans up on delete" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 64);
    try putShaped(r, 1, "graduated camping visited charities kits projects plants degree", .{});
    for (2..31) |i| {
        var buf: [64]u8 = undefined;
        try putShaped(r, i, try std.fmt.bufPrint(&buf, "ordinary filler document number {d}", .{i}), .{});
    }
    const found = try r.lexical(t.allocator, "p", ask("graduate camp visit charity kit project plant degree", 5), s.deadline());
    try t.expectEqual(@as(usize, 1), found.lexical.count);
    try t.expectEqual(@as(u64, 1), found.lexical.hits[0].memory_id);
    try t.expectEqual(@as(u32, 8), found.lexical.hits[0].term_matches);
    try s.remove(r, "p", 1);
    try t.expect(r.pools.get("p").?.lexical.postings.get("graduat") == null);
    try t.expect(r.pools.get("p").?.lexical.postings.get("charity") == null);
}

test "gate 2 strong-BM25 clause caps query at 24 distinct word terms while gate 2 std still admits high coverage" {
    const r = try Registry.create(t.allocator, 64 * 1024 * 1024);
    defer r.deinit();
    try s.createPool(r, "p", 64);
    const doc = "albatross bergamot cinnabar daffodil edelweiss flamingo gardenia hyacinth ibex jasmine kumquat lavender marigold narwhal oleander pangolin";
    try putShaped(r, 1, doc, .{});
    for (2..51) |i| {
        var buf: [64]u8 = undefined;
        try putShaped(r, i, try std.fmt.bufPrint(&buf, "ordinary filler document number {d}", .{i}), .{});
    }
    const ten = "albatross bergamot cinnabar daffodil edelweiss flamingo gardenia hyacinth ibex jasmine ";
    const oov14 = "qalpha qbravo qcharlie qdelta qecho qfoxtrot qgolf qhotel qindia qjuliet qkilo qlima qmike qnovember";
    // 24 distinct word terms (10 hit, 14 OOV): bm25 ~19.1, coverage ~0.35 -> passes gate2_strong.
    const at_cap = try r.lexical(t.allocator, "p", ask(ten ++ oov14, 5), s.deadline());
    try t.expectEqual(@as(usize, 1), at_cap.lexical.count);
    try t.expect(at_cap.lexical.hits[0].bm25 >= 10.0);
    try t.expect(at_cap.lexical.hits[0].coverage >= 0.25 and at_cap.lexical.hits[0].coverage < 0.55);
    // 25 distinct word terms (10 hit, 15 OOV): bm25 ~19.1, coverage ~0.34 -> blocked by word_terms > 24.
    const over_cap_q = ten ++ oov14 ++ " qoscar";
    try t.expectEqual(@as(usize, 0), (try r.lexical(t.allocator, "p", ask(over_cap_q, 5), s.deadline())).lexical.count);
    var lowered_cov = ask(over_cap_q, 5);
    lowered_cov.min_coverage = 0.30;
    try t.expectEqual(@as(usize, 1), (try r.lexical(t.allocator, "p", lowered_cov, s.deadline())).lexical.count);
    // 25 distinct word terms (16 hit, 9 OOV): coverage ~0.58 >= 0.55 -> still passes gate2_std.
    const high_cov_q = doc ++ " qalpha qbravo qcharlie qdelta qecho qfoxtrot qgolf qhotel qindia";
    const std_hit = try r.lexical(t.allocator, "p", ask(high_cov_q, 5), s.deadline());
    try t.expectEqual(@as(usize, 1), std_hit.lexical.count);
    try t.expect(std_hit.lexical.hits[0].coverage >= 0.55);
}
