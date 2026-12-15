//! Bounded no-touch Warm On-Demand Scan for exact, vector, context, and lexical recall.
const std = @import("std");
const Pool = @import("pool.zig").Pool;
const zone = @import("zone.zig");
const search = @import("search.zig");
const nearest = @import("nearest.zig");
const lexical = @import("lexical.zig");
const tokenize = @import("tokenize.zig");
const io = @import("../storage/io.zig");
const record = @import("../record.zig");
const vectors = @import("../vectors.zig");
const attention = @import("../telemetry/attention.zig");
const payload = @import("../protocol/payload.zig");
const private = @import("../protocol/private.zig");
const time = @import("../../platform/time.zig");

const id_score_weight: f64 = 2.5;
const strong_bm25_floor: f64 = 10.0;
const strong_coverage_floor: f64 = 0.25;
const max_strong_gate_word_terms: usize = 24;

pub fn scanSearch(
    scratch: std.mem.Allocator,
    data_dir: ?io.Dir,
    pool: *const Pool,
    input: payload.Search,
    now: u64,
    deadline_ns: i128,
    result: *search.Results,
) !void {
    const dir = data_dir orelse return;
    var it = pool.zone.warm.iterator();
    while (it.next()) |entry| {
        if (time.nanoTimestamp() >= deadline_ns) return error.Deadline;
        const meta = entry.value_ptr.*;
        if (!metaEligible(meta, input.tags, input.since_us, input.until_us, now)) continue;
        var arena = std.heap.ArenaAllocator.init(scratch);
        defer arena.deinit();
        const rec = try zone.disk.loadWarmRecord(arena.allocator(), dir, pool.id, meta.memory_id, meta.payload_sha256);
        result.records_examined += 1;
        if (attention.expired(rec.memory.retention, now)) continue;
        if (!std.mem.eql(u8, rec.memory.content, input.query)) continue;
        const hit: search.Hit = .{ .memory_id = meta.memory_id, .activation = attention.decay(rec.attention, now) };
        search.insert(result, hit, input.top_k, search.earlier);
    }
}

pub fn scanNearest(
    scratch: std.mem.Allocator,
    data_dir: ?io.Dir,
    pool: *const Pool,
    input: private.Nearest,
    query: []const f32,
    query_norm: f64,
    now: u64,
    clock: anytype,
    result: *nearest.Results,
) !void {
    const dir = data_dir orelse return;
    var it = pool.zone.warm.iterator();
    while (it.next()) |entry| {
        if (clock.passed()) return error.Deadline;
        const meta = entry.value_ptr.*;
        if (!metaEligible(meta, input.tags, input.since_us, input.until_us, now)) continue;
        var arena = std.heap.ArenaAllocator.init(scratch);
        defer arena.deinit();
        const rec = try zone.disk.loadWarmRecord(arena.allocator(), dir, pool.id, meta.memory_id, meta.payload_sha256);
        result.records_examined += 1;
        offerNearest(result, meta.memory_id, rec, input, query, query_norm, now);
    }
}

fn offerNearest(
    result: *nearest.Results,
    id: u64,
    rec: record.Canonical,
    input: private.Nearest,
    query: []const f32,
    query_norm: f64,
    now: u64,
) void {
    if (attention.expired(rec.memory.retention, now)) return;
    const stored_norm = vectors.norm(rec.memory.embedding.values) catch return;
    const score = nearest.cosine(query, rec.memory.embedding.values, query_norm, stored_norm);
    if (score < input.minimum_score) return;
    const hit: nearest.Hit = .{ .memory_id = id, .score = score, .salience = nearest.salience(rec, now) };
    search.insert(result, hit, input.limit, nearest.earlier);
}

pub fn scanNearestContext(
    scratch: std.mem.Allocator,
    data_dir: ?io.Dir,
    pool: *const Pool,
    input: private.NearestContext,
    query: []const f32,
    query_norm: f64,
    now: u64,
    clock: anytype,
    result: *nearest.Results,
) !void {
    const dir = data_dir orelse return;
    var it = pool.zone.warm.iterator();
    while (it.next()) |entry| {
        if (clock.passed()) return error.Deadline;
        const meta = entry.value_ptr.*;
        if (!meta.has_context) continue;
        if (!metaEligible(meta, input.tags, input.since_us, input.until_us, now)) continue;
        var arena = std.heap.ArenaAllocator.init(scratch);
        defer arena.deinit();
        const rec = try zone.disk.loadWarmRecord(arena.allocator(), dir, pool.id, meta.memory_id, meta.payload_sha256);
        result.records_examined += 1;
        offerContext(result, meta.memory_id, rec, input, query, query_norm, now);
    }
}

fn offerContext(
    result: *nearest.Results,
    id: u64,
    rec: record.Canonical,
    input: private.NearestContext,
    query: []const f32,
    query_norm: f64,
    now: u64,
) void {
    if (attention.expired(rec.memory.retention, now)) return;
    const ctx = rec.memory.context_embedding orelse return;
    if (!std.mem.eql(u8, ctx.space_id, input.embedding.space_id) or ctx.values.len != query.len) return;
    const v_norm = vectors.norm(ctx.values) catch return;
    const score = nearest.cosine(query, ctx.values, query_norm, v_norm);
    if (score < input.minimum_score) return;
    const hit: nearest.Hit = .{ .memory_id = id, .score = score, .salience = nearest.salience(rec, now) };
    search.insert(result, hit, input.limit, nearest.earlier);
}

pub fn scanLexical(
    scratch: std.mem.Allocator,
    data_dir: ?io.Dir,
    pool: *const Pool,
    input: private.Lexical,
    now: u64,
    clock: anytype,
    result: *lexical.Results,
) !void {
    const dir = data_dir orelse return;
    const qtoks = try tokenize.collect(scratch, input.query);
    defer qtoks.deinit(scratch);
    const corpus_n = @max(@as(usize, 1), pool.records.count() + pool.zone.warm.count());
    var it = pool.zone.warm.iterator();
    while (it.next()) |entry| {
        if (clock.passed()) return error.Deadline;
        const meta = entry.value_ptr.*;
        if (!metaEligible(meta, input.tags, input.since_us, input.until_us, now)) continue;
        try evalWarmLexical(scratch, dir, pool, meta, input, qtoks.terms, corpus_n, now, result);
    }
}

fn evalWarmLexical(
    scratch: std.mem.Allocator,
    dir: io.Dir,
    pool: *const Pool,
    meta: zone.WarmMeta,
    input: private.Lexical,
    qterms: []const tokenize.TermCount,
    corpus_n: usize,
    now: u64,
    result: *lexical.Results,
) !void {
    var arena = std.heap.ArenaAllocator.init(scratch);
    defer arena.deinit();
    const aa = arena.allocator();
    const rec = try zone.disk.loadWarmRecord(aa, dir, pool.id, meta.memory_id, meta.payload_sha256);
    result.records_examined += 1;
    if (attention.expired(rec.memory.retention, now)) return;
    if (std.mem.eql(u8, rec.memory.content, input.query)) {
        const hit: search.Hit = .{ .memory_id = meta.memory_id, .activation = attention.decay(rec.attention, now) };
        search.insert(&result.exact, hit, input.limit, search.earlier);
        return;
    }
    if (qterms.len == 0) return;
    const dtoks = try tokenize.collect(aa, rec.memory.content);
    scoreWarmLexical(pool, meta.memory_id, rec, dtoks, qterms, corpus_n, input, now, result);
}

const WarmLexScore = struct {
    bm25: f64 = 0.0,
    word_idf_sum: f64 = 0.0,
    total_word_idf: f64 = 0.0,
    id_idf_sum: f64 = 0.0,
    word_terms: usize = 0,
    id_matches: u32 = 0,
    term_matches: u32 = 0,
};

fn scoreWarmLexical(
    pool: *const Pool,
    id: u64,
    rec: record.Canonical,
    dtoks: tokenize.DocTokens,
    qterms: []const tokenize.TermCount,
    corpus_n: usize,
    input: private.Lexical,
    now: u64,
    result: *lexical.Results,
) void {
    const avgdl = warmAvgdl(pool, dtoks.doc_len);
    var acc: WarmLexScore = .{};
    for (qterms) |qt| {
        const tf = findTf(dtoks.terms, qt.term);
        const hot_df = if (pool.lexical.postings.get(qt.term)) |list| list.items.len else 0;
        const df = hot_df + @as(usize, if (tf > 0) 1 else 0);
        accumulateWarmTerm(&acc, qt.is_id, tf, df, dtoks.doc_len, avgdl, corpus_n);
    }
    offerWarmLexical(result, id, rec, acc, input, now);
}

fn accumulateWarmTerm(acc: *WarmLexScore, is_id: bool, tf: u16, df: usize, doc_len: u32, avgdl: f64, corpus_n: usize) void {
    if (is_id) {
        if (tf == 0 or !lexical.isDiscriminative(df, corpus_n)) return;
        acc.id_matches += 1;
        acc.id_idf_sum += lexical.idf(df, corpus_n);
        return;
    }
    acc.word_terms += 1;
    const term_idf = if (df > 0) lexical.idf(df, corpus_n) else lexical.idfOov(corpus_n);
    acc.total_word_idf += term_idf;
    if (tf == 0) return;
    acc.bm25 += lexical.bm25Term(tf, doc_len, avgdl, term_idf);
    acc.word_idf_sum += term_idf;
    acc.term_matches += 1;
}

fn offerWarmLexical(result: *lexical.Results, id: u64, rec: record.Canonical, acc: WarmLexScore, input: private.Lexical, now: u64) void {
    const coverage = if (acc.total_word_idf > 0.0) std.math.clamp(acc.word_idf_sum / acc.total_word_idf, 0.0, 1.0) else 0.0;
    const gate1 = acc.id_matches >= 1;
    const gate2_std = acc.term_matches >= 2 and acc.bm25 >= input.min_bm25 and coverage >= input.min_coverage;
    const strong_floor = @max(input.min_bm25, strong_bm25_floor);
    const gate2_strong = acc.word_terms <= max_strong_gate_word_terms and acc.term_matches >= 2 and acc.bm25 >= strong_floor and coverage >= strong_coverage_floor;
    if (!gate1 and !gate2_std and !gate2_strong) return;
    const hit: lexical.Hit = .{
        .memory_id = id,
        .score = @max(acc.bm25, acc.id_idf_sum * id_score_weight),
        .bm25 = acc.bm25,
        .coverage = coverage,
        .id_matches = acc.id_matches,
        .term_matches = acc.term_matches,
        .salience = nearest.salience(rec, now),
    };
    search.insert(&result.lexical, hit, input.limit, lexical.earlierHit);
}

fn warmAvgdl(pool: *const Pool, doc_len: u32) f64 {
    if (pool.records.count() > 0 and pool.lexical.total_tokens > 0) {
        return @as(f64, @floatFromInt(pool.lexical.total_tokens)) / @as(f64, @floatFromInt(pool.records.count()));
    }
    return @floatFromInt(@max(@as(u32, 1), doc_len));
}

fn findTf(terms: []const tokenize.TermCount, target: []const u8) u16 {
    for (terms) |item| if (std.mem.eql(u8, item.term, target)) return item.tf;
    return 0;
}

fn metaEligible(meta: zone.WarmMeta, tags: []const []const u8, since_us: ?u64, until_us: ?u64, now: u64) bool {
    if (zone.warmExpired(meta, now)) return false;
    if (!zone.inWindow(meta.occurred_at_us, since_us, until_us)) return false;
    return zone.tagsMatch(meta.tags, tags);
}
