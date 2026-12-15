//! Derived in-RAM hybrid lexical + identifier index and two-gate BM25 scorer.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
const Registry = @import("state.zig").Registry;
const Pool = @import("pool.zig").Pool;
const Node = @import("node.zig").Node;
const Lexical = @import("../protocol/private.zig").Lexical;
const Canonical = @import("../record.zig").Canonical;
const attention = @import("../telemetry/attention.zig");
const search = @import("search.zig");
const zone = @import("zone.zig");
const zone_scan = @import("zone_scan.zig");
const tokenize = @import("tokenize.zig");
const time = @import("../../platform/time.zig");

const check_interval: usize = 64;
const bm25_k1: f64 = 1.2;
const bm25_b: f64 = 0.75;
const id_score_weight: f64 = 2.5;
const strong_bm25_floor: f64 = 10.0;
const strong_coverage_floor: f64 = 0.25;
const max_strong_gate_word_terms: usize = 24;

pub const Posting = struct {
    memory_id: u64,
    tf: u16,
};

pub const PreparedTerm = struct {
    term: []u8,
    tf: u16,
    prealloc: ?[]Posting = null,
};

pub const PreparedDoc = struct {
    memory_id: u64 = 0,
    doc_len: u32 = 0,
    terms: []PreparedTerm = &.{},

    pub fn abort(self: *PreparedDoc, b: *Budget) void {
        freePreparedDoc(b.allocator(), self);
    }
};

pub const PreparedBatch = struct {
    docs: [4]PreparedDoc = @splat(.{}),
    count: usize = 0,

    pub fn abort(self: *PreparedBatch, b: *Budget) void {
        const a = b.allocator();
        for (self.docs[0..self.count]) |*doc| freePreparedDoc(a, doc);
        self.count = 0;
    }
};

pub const Index = struct {
    postings: std.StringHashMapUnmanaged(std.ArrayList(Posting)) = .empty,
    total_tokens: u64 = 0,

    pub const deinit = destroyIndex;
    pub const prepareOne = implPrepareOne;
    pub const prepareBatch = implPrepareBatch;
    pub const prepareSlice = implPrepareSlice;
    pub const freePreparedSlice = implFreePreparedSlice;
    pub const applyDoc = implApplyDoc;
    pub const remove = implRemove;
};

pub const Hit = struct {
    memory_id: u64,
    score: f64,
    bm25: f64,
    coverage: f64,
    id_matches: u32,
    term_matches: u32,
    salience: f64,
};

pub const ExactList = struct { hits: [100]search.Hit = undefined, count: usize = 0 };
pub const HitList = struct { hits: [100]Hit = undefined, count: usize = 0 };

pub const Results = struct {
    exact: ExactList = .{},
    lexical: HitList = .{},
    records_examined: usize = 0,
};

pub const Deadline = struct {
    deadline_ns: i128,
    pub fn passed(self: Deadline) bool {
        return time.nanoTimestamp() >= self.deadline_ns;
    }
};

const Accum = struct {
    bm25: f64 = 0.0,
    word_idf_sum: f64 = 0.0,
    id_idf_sum: f64 = 0.0,
    id_matches: u32 = 0,
    term_matches: u32 = 0,
};

const QueryStats = struct {
    total_word_idf: f64 = 0.0,
    word_terms: usize = 0,
};

fn destroyIndex(self: *Index, b: *Budget) void {
    const a = b.allocator();
    var it = self.postings.iterator();
    while (it.next()) |entry| {
        entry.value_ptr.deinit(a);
        a.free(entry.key_ptr.*);
    }
    self.postings.deinit(a);
    self.* = .{};
}

fn freePreparedDoc(a: std.mem.Allocator, doc: *PreparedDoc) void {
    for (doc.terms) |item| {
        if (item.term.len > 0) a.free(item.term);
        if (item.prealloc) |buf| a.free(buf);
    }
    if (doc.terms.len > 0) a.free(doc.terms);
    doc.* = .{};
}

fn implPrepareOne(self: *Index, b: *Budget, node: *Node, replacing: bool) !PreparedDoc {
    var nodes = [1]*Node{node};
    const replacing_count: usize = if (replacing) 1 else 0;
    const batch = try implPrepareBatch(self, b, &nodes, replacing_count);
    return batch.docs[0];
}

fn implPrepareBatch(self: *Index, b: *Budget, nodes: []const *Node, replacing_count: usize) !PreparedBatch {
    std.debug.assert(nodes.len <= 4);
    const a = b.allocator();
    var batch: PreparedBatch = .{};
    errdefer batch.abort(b);
    for (nodes, 0..) |node, idx| {
        batch.docs[idx] = try buildPreparedDoc(a, node);
        batch.count = idx + 1;
        node.doc_len = batch.docs[idx].doc_len;
    }
    try reserveBatch(self, a, batch.docs[0..batch.count], replacing_count);
    return batch;
}

fn implPrepareSlice(self: *Index, b: *Budget, nodes: []const *Node, replacing_count: usize) ![]PreparedDoc {
    if (nodes.len == 0) return &.{};
    const a = b.allocator();
    const docs = try a.alloc(PreparedDoc, nodes.len);
    var built: usize = 0;
    errdefer {
        for (docs[0..built]) |*doc| freePreparedDoc(a, doc);
        a.free(docs);
    }
    for (nodes, 0..) |node, idx| {
        docs[idx] = try buildPreparedDoc(a, node);
        built = idx + 1;
        node.doc_len = docs[idx].doc_len;
    }
    try reserveBatch(self, a, docs, replacing_count);
    return docs;
}

fn implFreePreparedSlice(b: *Budget, docs: []PreparedDoc) void {
    if (docs.len == 0) return;
    const a = b.allocator();
    for (docs) |*doc| freePreparedDoc(a, doc);
    a.free(docs);
}

fn buildPreparedDoc(a: std.mem.Allocator, node: *const Node) !PreparedDoc {
    const collected = try tokenize.collect(a, node.record.memory.content);
    var moved = false;
    errdefer if (!moved) collected.deinit(a);
    const terms: []PreparedTerm = if (collected.terms.len > 0) try a.alloc(PreparedTerm, collected.terms.len) else &.{};
    moved = true;
    for (collected.terms, terms) |src, *dst| dst.* = .{ .term = src.term, .tf = src.tf };
    a.free(collected.terms);
    return .{ .memory_id = node.id, .doc_len = collected.doc_len, .terms = terms };
}

fn reserveBatch(self: *Index, a: std.mem.Allocator, docs: []PreparedDoc, replacing_count: usize) !void {
    var counts: std.StringHashMapUnmanaged(u8) = .empty;
    defer counts.deinit(a);
    try countBatchTerms(a, &counts, docs);
    var new_slots: usize = 0;
    var it = counts.iterator();
    while (it.next()) |entry| {
        const count: usize = entry.value_ptr.*;
        if (self.postings.getPtr(entry.key_ptr.*)) |list| {
            try list.ensureUnusedCapacity(a, count);
            if (list.items.len <= replacing_count) new_slots += 1 else entry.value_ptr.* = 0;
        } else {
            new_slots += 1;
        }
    }
    if (new_slots == 0) return;
    try self.postings.ensureUnusedCapacity(a, @intCast(new_slots));
    try assignPreallocs(a, &counts, docs);
}

fn countBatchTerms(a: std.mem.Allocator, counts: *std.StringHashMapUnmanaged(u8), docs: []const PreparedDoc) !void {
    for (docs) |doc| {
        for (doc.terms) |item| {
            const gop = try counts.getOrPut(a, item.term);
            if (gop.found_existing) gop.value_ptr.* += 1 else gop.value_ptr.* = 1;
        }
    }
}

fn assignPreallocs(a: std.mem.Allocator, counts: *std.StringHashMapUnmanaged(u8), docs: []PreparedDoc) !void {
    for (docs) |*doc| {
        for (doc.terms) |*item| {
            const slot = counts.getPtr(item.term) orelse continue;
            if (slot.* == 0) continue;
            item.prealloc = try a.alloc(Posting, slot.*);
            slot.* = 0;
        }
    }
}

fn implApplyDoc(self: *Index, b: *Budget, doc: *PreparedDoc) void {
    const a = b.allocator();
    for (doc.terms) |*item| {
        if (self.postings.getPtr(item.term)) |list| {
            list.appendAssumeCapacity(.{ .memory_id = doc.memory_id, .tf = item.tf });
            a.free(item.term);
            if (item.prealloc) |buf| a.free(buf);
        } else {
            const buf = item.prealloc.?;
            buf[0] = .{ .memory_id = doc.memory_id, .tf = item.tf };
            const list: std.ArrayList(Posting) = .{ .items = buf[0..1], .capacity = buf.len };
            self.postings.putAssumeCapacity(item.term, list);
        }
        item.term = &.{};
        item.prealloc = null;
    }
    if (doc.terms.len > 0) a.free(doc.terms);
    doc.terms = &.{};
    self.total_tokens += doc.doc_len;
    doc.doc_len = 0;
}

fn implRemove(self: *Index, b: *Budget, node: *const Node) void {
    const a = b.allocator();
    var it = tokenize.Iterator.init(node.record.memory.content);
    var buf: [tokenize.buf_len]u8 = undefined;
    while (it.next(&buf)) |tok| removePosting(self, a, tok.text, node.id);
    self.total_tokens -= node.doc_len;
}

fn removePosting(self: *Index, a: std.mem.Allocator, term: []const u8, id: u64) void {
    const list = self.postings.getPtr(term) orelse return;
    const idx = findPosting(list.items, id) orelse return;
    _ = list.swapRemove(idx);
    if (list.items.len != 0) return;
    list.deinit(a);
    const removed = self.postings.fetchRemove(term).?;
    a.free(removed.key);
}

fn findPosting(items: []const Posting, id: u64) ?usize {
    for (items, 0..) |item, i| if (item.memory_id == id) return i;
    return null;
}

pub fn lexical(self: *Registry, a: std.mem.Allocator, pool_id: []const u8, input: Lexical, deadline_ns: i128) !Results {
    return scan(self, a, pool_id, input, deadline_ns, time.micros(), Deadline{ .deadline_ns = deadline_ns });
}

/// Read-only hybrid exact + identifier + BM25 query; never mutates telemetry or returns partial answers.
pub fn scan(self: *Registry, a: std.mem.Allocator, pool_id: []const u8, input: Lexical, deadline_ns: i128, now: u64, clock: anytype) !Results {
    try @import("../validation.zig").poolId(pool_id);
    try input.validate();
    try self.mutex.lockUntil(deadline_ns);
    defer self.mutex.unlock();
    self.searches +|= 1;
    const pool = self.pools.get(pool_id) orelse return error.PoolNotFound;
    if (clock.passed()) return error.Deadline;
    var result: Results = .{};
    try collectExact(pool, input, now, clock, &result);
    const live_count = pool.records.count();
    if (live_count > 0) try collectLexical(a, pool, input, live_count, now, clock, &result);
    const hot_hits = result.exact.count + result.lexical.count;
    if (zone.shouldScanWarm(pool, hot_hits, input.limit, input.since_us, input.until_us)) {
        try zone_scan.scanLexical(a, self.data_dir, pool, input, now, clock, &result);
    }
    if (clock.passed()) return error.Deadline;
    self.matches +|= result.exact.count + result.lexical.count;
    return result;
}

fn collectExact(pool: *Pool, input: Lexical, now: u64, clock: anytype, result: *Results) !void {
    const hash = @import("../../kernel/hash.zig").murmurHash3(0x12345678)(input.query);
    if (!pool.maybe(hash)) return;
    var next = pool.contents.get(hash);
    while (next) |node| {
        if (result.records_examined % check_interval == 0 and clock.passed()) return error.Deadline;
        result.records_examined += 1;
        next = node.next;
        if (attention.expired(node.record.memory.retention, now)) continue;
        if (!zone.inWindow(node.record.occurred_at_us, input.since_us, input.until_us)) continue;
        if (!std.mem.eql(u8, node.record.memory.content, input.query)) continue;
        if (!search.tagged(node.record.memory.tags, input.tags)) continue;
        const hit: search.Hit = .{ .memory_id = node.id, .activation = attention.decay(node.record.attention, now) };
        search.insert(&result.exact, hit, input.limit, earlierExact);
    }
}

fn collectLexical(a: std.mem.Allocator, pool: *const Pool, input: Lexical, live_count: usize, now: u64, clock: anytype, result: *Results) !void {
    const query_tokens = try tokenize.collect(a, input.query);
    defer query_tokens.deinit(a);
    if (query_tokens.terms.len == 0) return;
    var candidates: std.AutoHashMapUnmanaged(u64, Accum) = .empty;
    defer candidates.deinit(a);
    const avgdl = poolAvgdl(pool, live_count);
    const stats = try accumulateQuery(a, pool, &candidates, query_tokens.terms, live_count, avgdl, clock);
    var it = candidates.iterator();
    while (it.next()) |entry| {
        if (result.records_examined % check_interval == 0 and clock.passed()) return error.Deadline;
        result.records_examined += 1;
        const node = pool.records.get(entry.key_ptr.*) orelse continue;
        offerCandidate(result, node, entry.value_ptr.*, input, stats, now);
    }
}

fn accumulateQuery(a: std.mem.Allocator, pool: *const Pool, candidates: *std.AutoHashMapUnmanaged(u64, Accum), terms: []const tokenize.TermCount, live_count: usize, avgdl: f64, clock: anytype) !QueryStats {
    var stats: QueryStats = .{};
    var steps: usize = 0;
    for (terms) |item| {
        if (item.is_id) {
            try accumulateIdTerm(a, pool, candidates, item.term, live_count, &steps, clock);
            continue;
        }
        stats.word_terms += 1;
        stats.total_word_idf += try accumulateWordTerm(a, pool, candidates, item.term, live_count, avgdl, &steps, clock);
    }
    return stats;
}

fn accumulateIdTerm(a: std.mem.Allocator, pool: *const Pool, candidates: *std.AutoHashMapUnmanaged(u64, Accum), term: []const u8, live_count: usize, steps: *usize, clock: anytype) !void {
    const list = pool.lexical.postings.get(term) orelse return;
    if (!isDiscriminative(list.items.len, live_count)) return;
    const term_idf = idf(list.items.len, live_count);
    for (list.items) |posting| {
        if (steps.* % check_interval == 0 and clock.passed()) return error.Deadline;
        steps.* += 1;
        const gop = try candidates.getOrPut(a, posting.memory_id);
        if (!gop.found_existing) gop.value_ptr.* = .{};
        gop.value_ptr.id_matches += 1;
        gop.value_ptr.id_idf_sum += term_idf;
    }
}

fn accumulateWordTerm(a: std.mem.Allocator, pool: *const Pool, candidates: *std.AutoHashMapUnmanaged(u64, Accum), term: []const u8, live_count: usize, avgdl: f64, steps: *usize, clock: anytype) !f64 {
    const list = pool.lexical.postings.get(term) orelse return idfOov(live_count);
    if (list.items.len == 0) return idfOov(live_count);
    const term_idf = idf(list.items.len, live_count);
    for (list.items) |posting| {
        if (steps.* % check_interval == 0 and clock.passed()) return error.Deadline;
        steps.* += 1;
        const node = pool.records.get(posting.memory_id) orelse continue;
        const gop = try candidates.getOrPut(a, posting.memory_id);
        if (!gop.found_existing) gop.value_ptr.* = .{};
        gop.value_ptr.bm25 += bm25Term(posting.tf, node.doc_len, avgdl, term_idf);
        gop.value_ptr.word_idf_sum += term_idf;
        gop.value_ptr.term_matches += 1;
    }
    return term_idf;
}

fn offerCandidate(result: *Results, node: *const Node, acc: Accum, input: Lexical, stats: QueryStats, now: u64) void {
    const memory = node.record.memory;
    if (attention.expired(memory.retention, now)) return;
    if (!zone.inWindow(node.record.occurred_at_us, input.since_us, input.until_us)) return;
    if (!search.tagged(memory.tags, input.tags)) return;
    if (inExact(result.exact.hits[0..result.exact.count], node.id)) return;
    const coverage = if (stats.total_word_idf > 0.0) std.math.clamp(acc.word_idf_sum / stats.total_word_idf, 0.0, 1.0) else 0.0;
    const gate1 = acc.id_matches >= 1;
    const gate2_std = acc.term_matches >= 2 and acc.bm25 >= input.min_bm25 and coverage >= input.min_coverage;
    const strong_floor = @max(input.min_bm25, strong_bm25_floor);
    const gate2_strong = stats.word_terms <= max_strong_gate_word_terms and acc.term_matches >= 2 and acc.bm25 >= strong_floor and coverage >= strong_coverage_floor;
    if (!gate1 and !gate2_std and !gate2_strong) return;
    const score = @max(acc.bm25, acc.id_idf_sum * id_score_weight);
    const hit: Hit = .{
        .memory_id = node.id,
        .score = score,
        .bm25 = acc.bm25,
        .coverage = coverage,
        .id_matches = acc.id_matches,
        .term_matches = acc.term_matches,
        .salience = salience(node.record, now),
    };
    search.insert(&result.lexical, hit, input.limit, earlierHit);
}

fn poolAvgdl(pool: *const Pool, live_count: usize) f64 {
    const denom: f64 = @floatFromInt(@max(@as(usize, 1), live_count));
    const avg = @as(f64, @floatFromInt(pool.lexical.total_tokens)) / denom;
    return if (avg > 0.0) avg else 1.0;
}

pub fn isDiscriminative(df: usize, live_count: usize) bool {
    return df > 0 and df < live_count and df <= @max(@as(usize, 1), live_count / 5);
}

pub fn idf(df: usize, live_count: usize) f64 {
    const n_f: f64 = @floatFromInt(live_count);
    const df_f: f64 = @floatFromInt(@min(df, live_count));
    return @log(1.0 + (n_f - df_f + 0.5) / (df_f + 0.5));
}

pub fn idfOov(live_count: usize) f64 {
    const n_f: f64 = @floatFromInt(live_count);
    return @log(1.0 + (n_f + 0.5) / 0.5);
}

pub fn bm25Term(tf_raw: u16, dl_raw: u32, avgdl: f64, term_idf: f64) f64 {
    const tf: f64 = @floatFromInt(tf_raw);
    const dl: f64 = @floatFromInt(dl_raw);
    const denom = tf + bm25_k1 * (1.0 - bm25_b + bm25_b * (dl / avgdl));
    return term_idf * (tf * (bm25_k1 + 1.0)) / denom;
}

fn salience(record: Canonical, now: u64) f64 {
    if (record.memory.retention.pinned) return 1;
    const elapsed: f64 = @floatFromInt(now -| record.attention.updated_at_us);
    const half_life: f64 = @floatFromInt(@max(record.attention.half_life_us, 1));
    return 0.8 * (std.math.clamp(record.attention.activation, 0, 1) * std.math.exp2(-elapsed / half_life));
}

fn key(value: f64) i64 {
    const bits: i64 = @bitCast(value);
    return bits ^ @as(i64, @bitCast(@as(u64, @bitCast(bits >> 63)) >> 1));
}

fn earlierExact(a: search.Hit, b: search.Hit) bool {
    return a.activation > b.activation or (a.activation == b.activation and a.memory_id < b.memory_id);
}

pub fn earlierHit(a: Hit, b: Hit) bool {
    if (key(a.score) != key(b.score)) return key(a.score) > key(b.score);
    if (key(a.salience) != key(b.salience)) return key(a.salience) > key(b.salience);
    return a.memory_id < b.memory_id;
}

fn inExact(hits: []const search.Hit, id: u64) bool {
    for (hits) |hit| if (hit.memory_id == id) return true;
    return false;
}
