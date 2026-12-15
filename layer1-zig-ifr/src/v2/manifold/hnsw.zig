//! Migrated from inbed (Apache-2.0/MIT, commit 55c3172).
const std = @import("std");
const types = @import("types.zig");
const simd = @import("simd.zig");
const quant = @import("quant.zig");

const MAX_HNSW_LEVEL: u8 = 16;
const NO_UPPER: u32 = std.math.maxInt(u32);
const STACK_VIS_LEN: usize = 4096;

pub const Hit = struct { id: types.RecordId, score: f32 };
pub const Metric = enum { i8_scaled, bin1 };

pub const HnswParams = struct {
    dim: u16,
    metric: Metric = .i8_scaled,
    m: u16 = 16,
    ef_construction: u16 = 64,
    seed: u64 = 0x9E3779B97F4A7C15,
};

const Cand = struct { node: u32, id: types.RecordId, score: f32 };
const MaxHeap = std.PriorityQueue(Cand, void, cmpMax);
const MinHeap = std.PriorityQueue(Cand, void, cmpMin);

const InsertScratch = struct {
    visited_gen: std.ArrayListUnmanaged(u32) = .empty,
    gen: u32 = 0,
    cands: MaxHeap = .empty,
    results: MinHeap = .empty,
    found: std.ArrayListUnmanaged(Cand) = .empty,
    selected: std.ArrayListUnmanaged(u32) = .empty,
    pruned: std.ArrayListUnmanaged(u32) = .empty,
    scored: std.ArrayListUnmanaged(Cand) = .empty,

    fn deinit(self: *InsertScratch, gpa: std.mem.Allocator) void {
        self.visited_gen.deinit(gpa);
        self.cands.deinit(gpa);
        self.results.deinit(gpa);
        self.found.deinit(gpa);
        self.selected.deinit(gpa);
        self.pruned.deinit(gpa);
        self.scored.deinit(gpa);
    }
};

/// Thread-safe stack-backed open-addressed visited set with heap overflow promotion.
const QueryVisited = struct {
    slots: []u32,
    count: usize = 0,
    heap_owned: bool = false,

    fn init(stack_buf: *[STACK_VIS_LEN]u32) QueryVisited {
        @memset(stack_buf, NO_UPPER);
        return .{ .slots = stack_buf };
    }
    fn deinit(self: *QueryVisited, gpa: std.mem.Allocator) void {
        if (self.heap_owned) gpa.free(self.slots);
    }
    fn testAndSet(self: *QueryVisited, gpa: std.mem.Allocator, node: u32) !bool {
        if (self.count * 2 >= self.slots.len) try growQueryVisited(self, gpa);
        const mask = self.slots.len - 1;
        var idx = (@as(usize, node *% 2654435761) >> 12) & mask;
        while (true) {
            const cur = self.slots[idx];
            if (cur == node) return true;
            if (cur == NO_UPPER) {
                self.slots[idx] = node;
                self.count += 1;
                return false;
            }
            idx = (idx + 1) & mask;
        }
    }
};

fn growQueryVisited(self: *QueryVisited, gpa: std.mem.Allocator) !void {
    const new_len = self.slots.len * 2;
    const next = try gpa.alloc(u32, new_len);
    @memset(next, NO_UPPER);
    const mask = new_len - 1;
    for (self.slots) |v| {
        if (v == NO_UPPER) continue;
        var idx = (@as(usize, v *% 2654435761) >> 12) & mask;
        while (next[idx] != NO_UPPER) idx = (idx + 1) & mask;
        next[idx] = v;
    }
    if (self.heap_owned) gpa.free(self.slots);
    self.slots = next;
    self.heap_owned = true;
}

/// Flat-arena HNSW: contiguous layer-0 adjacency plus sparse upper-layer pool.
pub const Hnsw = struct {
    params: HnswParams,
    vectors: std.ArrayListUnmanaged(u8) = .empty,
    ids: std.ArrayListUnmanaged(types.RecordId) = .empty,
    l0_links: std.ArrayListUnmanaged(u32) = .empty,
    l0_counts: std.ArrayListUnmanaged(u16) = .empty,
    node_level: std.ArrayListUnmanaged(u8) = .empty,
    upper_off: std.ArrayListUnmanaged(u32) = .empty,
    upper_links: std.ArrayListUnmanaged(u32) = .empty,
    upper_counts: std.ArrayListUnmanaged(u16) = .empty,
    scratch: InsertScratch = .{},
    entry: ?u32 = null,
    max_level: u8 = 0,
    rng: std.Random.DefaultPrng,

    pub fn init(params: HnswParams) Hnsw {
        return .{ .params = params, .rng = std.Random.DefaultPrng.init(params.seed) };
    }
    pub fn deinit(self: *Hnsw, gpa: std.mem.Allocator) void {
        deinitGraph(self, gpa);
    }
    pub fn rowStride(self: *const Hnsw) usize {
        return computeStride(self.params);
    }
    pub fn ensureTotalCapacity(self: *Hnsw, gpa: std.mem.Allocator, expected: usize) !void {
        return reserveGraph(self, gpa, expected);
    }
    pub fn shrinkScratch(self: *Hnsw, gpa: std.mem.Allocator) void {
        self.scratch.deinit(gpa);
        self.scratch = .{};
    }
    pub fn insert(self: *Hnsw, gpa: std.mem.Allocator, id: types.RecordId, coarse_row: []const u8) !void {
        return insertNode(self, gpa, id, coarse_row);
    }
    pub fn search(self: *const Hnsw, gpa: std.mem.Allocator, query_row: []const u8, top_k: usize, ef_search: u16, out: *std.ArrayListUnmanaged(Hit)) !void {
        return searchGraph(self, gpa, query_row, top_k, ef_search, out);
    }
    pub fn len(self: *const Hnsw) usize {
        return self.ids.items.len;
    }
};

fn computeStride(p: HnswParams) usize {
    const d: usize = p.dim;
    return switch (p.metric) {
        .i8_scaled => 4 + d,
        .bin1 => (d + 7) / 8,
    };
}

fn capLayer(m: u16, layer: usize) usize {
    const base: usize = @max(@as(usize, m), 1);
    return if (layer == 0) base * 2 else base;
}

fn deinitGraph(self: *Hnsw, gpa: std.mem.Allocator) void {
    self.vectors.deinit(gpa);
    self.ids.deinit(gpa);
    self.l0_links.deinit(gpa);
    self.l0_counts.deinit(gpa);
    self.node_level.deinit(gpa);
    self.upper_off.deinit(gpa);
    self.upper_links.deinit(gpa);
    self.upper_counts.deinit(gpa);
    self.scratch.deinit(gpa);
    self.entry = null;
    self.max_level = 0;
}

fn reserveGraph(self: *Hnsw, gpa: std.mem.Allocator, n: usize) !void {
    if (n == 0) return;
    const cap0 = capLayer(self.params.m, 0);
    try self.vectors.ensureTotalCapacity(gpa, n * computeStride(self.params));
    try self.ids.ensureTotalCapacity(gpa, n);
    try self.l0_links.ensureTotalCapacity(gpa, n * cap0);
    try self.l0_counts.ensureTotalCapacity(gpa, n);
    try self.node_level.ensureTotalCapacity(gpa, n);
    try self.upper_off.ensureTotalCapacity(gpa, n);
}

fn sampleLevel(rng: *std.Random.DefaultPrng, m: u16) u8 {
    const base: f64 = @floatFromInt(@max(m, 2));
    const u = @max(rng.random().float(f64), 1e-12);
    const raw = @floor(-@log(u) / @log(base));
    return @intFromFloat(@min(raw, @as(f64, MAX_HNSW_LEVEL)));
}

fn rowSlice(self: *const Hnsw, node: u32) []const u8 {
    const stride = computeStride(self.params);
    const off = @as(usize, node) * stride;
    return self.vectors.items[off .. off + stride];
}

fn adjConst(self: *const Hnsw, node: u32, layer: usize) []const u32 {
    if (layer == 0) {
        const cap0 = capLayer(self.params.m, 0);
        const cnt: usize = self.l0_counts.items[node];
        return self.l0_links.items[@as(usize, node) * cap0 ..][0..cnt];
    }
    const cap_u = capLayer(self.params.m, 1);
    const slot = @as(usize, self.upper_off.items[node]) + (layer - 1);
    const cnt: usize = self.upper_counts.items[slot];
    return self.upper_links.items[slot * cap_u ..][0..cnt];
}

fn adjBufMut(self: *Hnsw, node: u32, layer: usize) struct { buf: []u32, cnt: *u16 } {
    if (layer == 0) {
        const cap0 = capLayer(self.params.m, 0);
        return .{ .buf = self.l0_links.items[@as(usize, node) * cap0 ..][0..cap0], .cnt = &self.l0_counts.items[node] };
    }
    const cap_u = capLayer(self.params.m, 1);
    const slot = @as(usize, self.upper_off.items[node]) + (layer - 1);
    return .{ .buf = self.upper_links.items[slot * cap_u ..][0..cap_u], .cnt = &self.upper_counts.items[slot] };
}

fn rowSimilarity(self: *const Hnsw, a: []const u8, b: []const u8) types.Error!f32 {
    const s = switch (self.params.metric) {
        .i8_scaled => try quant.dotI8Rows(a, b),
        .bin1 => simd.cosineBin(a, b, self.params.dim),
    };
    return if (std.math.isNan(s)) -std.math.inf(f32) else s;
}

fn validateRow(self: *const Hnsw, row: []const u8) types.Error!void {
    if (self.params.dim == 0 or self.params.m == 0) return error.InvalidArg;
    if (capLayer(self.params.m, 0) > std.math.maxInt(u16)) return error.InvalidArg;
    if (row.len != computeStride(self.params)) return error.InvalidArg;
}

fn insertNode(self: *Hnsw, gpa: std.mem.Allocator, id: types.RecordId, coarse_row: []const u8) !void {
    try validateRow(self, coarse_row);
    const n = self.ids.items.len;
    if (n >= NO_UPPER) return error.InvalidArg;
    const new_node: u32 = @intCast(n);
    const lvl = sampleLevel(&self.rng, self.params.m);
    const cap0 = capLayer(self.params.m, 0);
    const cap_u = capLayer(self.params.m, 1);
    const u_slots: usize = lvl;
    if (self.upper_counts.items.len + u_slots >= NO_UPPER) return error.InvalidArg;

    try self.vectors.ensureUnusedCapacity(gpa, coarse_row.len);
    try self.ids.ensureUnusedCapacity(gpa, 1);
    try self.l0_links.ensureUnusedCapacity(gpa, cap0);
    try self.l0_counts.ensureUnusedCapacity(gpa, 1);
    try self.node_level.ensureUnusedCapacity(gpa, 1);
    try self.upper_off.ensureUnusedCapacity(gpa, 1);
    if (u_slots > 0) {
        try self.upper_links.ensureUnusedCapacity(gpa, u_slots * cap_u);
        try self.upper_counts.ensureUnusedCapacity(gpa, u_slots);
    }

    const u_off: u32 = if (u_slots > 0) @intCast(self.upper_counts.items.len) else NO_UPPER;
    self.vectors.appendSliceAssumeCapacity(coarse_row);
    self.ids.appendAssumeCapacity(id);
    self.l0_links.items.len += cap0;
    self.l0_counts.appendAssumeCapacity(0);
    self.node_level.appendAssumeCapacity(lvl);
    self.upper_off.appendAssumeCapacity(u_off);
    if (u_slots > 0) {
        self.upper_links.items.len += u_slots * cap_u;
        self.upper_counts.appendNTimesAssumeCapacity(0, u_slots);
    }
    try linkInsertedNode(self, gpa, new_node, lvl, coarse_row);
}

fn linkInsertedNode(self: *Hnsw, gpa: std.mem.Allocator, node: u32, lvl: u8, row: []const u8) !void {
    var ep = self.entry orelse {
        self.entry = node;
        self.max_level = lvl;
        return;
    };
    var desc: usize = self.max_level;
    while (desc > lvl) : (desc -= 1) ep = try greedyLayer(self, row, ep, desc);
    const ef_c: usize = @max(@as(usize, self.params.ef_construction), 1);
    var layer: usize = @as(usize, @min(lvl, self.max_level)) + 1;
    while (layer > 0) {
        layer -= 1;
        try searchLayerInsert(self, gpa, row, ep, ef_c, layer);
        if (self.scratch.found.items.len > 0) ep = self.scratch.found.items[0].node;
        try connectAtLayer(self, gpa, node, layer);
    }
    if (lvl > self.max_level) {
        self.entry = node;
        self.max_level = lvl;
    }
}

fn nextGen(sc: *InsertScratch, gpa: std.mem.Allocator, n_nodes: usize) !u32 {
    if (sc.visited_gen.items.len < n_nodes) {
        const old = sc.visited_gen.items.len;
        try sc.visited_gen.resize(gpa, n_nodes);
        @memset(sc.visited_gen.items[old..], 0);
    }
    sc.gen +%= 1;
    if (sc.gen == 0) {
        @memset(sc.visited_gen.items, 0);
        sc.gen = 1;
    }
    return sc.gen;
}

fn searchLayerInsert(self: *Hnsw, gpa: std.mem.Allocator, query: []const u8, ep: u32, ef: usize, layer: usize) !void {
    const sc = &self.scratch;
    sc.found.clearRetainingCapacity();
    sc.cands.clearRetainingCapacity();
    sc.results.clearRetainingCapacity();
    const gen = try nextGen(sc, gpa, self.ids.items.len);
    const start = Cand{ .node = ep, .id = self.ids.items[ep], .score = try rowSimilarity(self, query, rowSlice(self, ep)) };
    sc.visited_gen.items[ep] = gen;
    try sc.cands.push(gpa, start);
    try sc.results.push(gpa, start);
    while (sc.cands.pop()) |cur| {
        if (sc.results.count() >= ef and cmpMax({}, cur, sc.results.peek().?) == .gt) break;
        const adj = adjConst(self, cur.node, layer);
        for (adj, 0..) |nb, k| {
            if (k + 1 < adj.len) @prefetch(rowSlice(self, adj[k + 1]).ptr, .{ .rw = .read, .locality = 1, .cache = .data });
            if (sc.visited_gen.items[nb] == gen) continue;
            sc.visited_gen.items[nb] = gen;
            try considerCand(self, gpa, query, nb, ef, &sc.cands, &sc.results);
        }
    }
    try sc.found.appendSlice(gpa, sc.results.items);
    std.sort.pdq(Cand, sc.found.items, {}, candLessThan);
}

fn searchGraph(self: *const Hnsw, gpa: std.mem.Allocator, query_row: []const u8, top_k: usize, ef_search: u16, out: *std.ArrayListUnmanaged(Hit)) !void {
    out.clearRetainingCapacity();
    try validateRow(self, query_row);
    var ep = self.entry orelse return;
    if (top_k == 0) return;
    var layer: usize = self.max_level;
    while (layer > 0) : (layer -= 1) ep = try greedyLayer(self, query_row, ep, layer);

    var stack_vis: [STACK_VIS_LEN]u32 = undefined;
    var visited = QueryVisited.init(&stack_vis);
    defer visited.deinit(gpa);
    var cands: MaxHeap = .empty;
    defer cands.deinit(gpa);
    var results: MinHeap = .empty;
    defer results.deinit(gpa);
    const ef = @max(top_k, @as(usize, ef_search));
    const start = Cand{ .node = ep, .id = self.ids.items[ep], .score = try rowSimilarity(self, query_row, rowSlice(self, ep)) };
    _ = try visited.testAndSet(gpa, ep);
    try cands.push(gpa, start);
    try results.push(gpa, start);
    try runQueryLoop(self, gpa, query_row, ef, &visited, &cands, &results);
    std.sort.pdq(Cand, results.items, {}, candLessThan);
    const take = @min(top_k, results.items.len);
    try out.ensureTotalCapacity(gpa, take);
    for (results.items[0..take]) |c| out.appendAssumeCapacity(.{ .id = c.id, .score = c.score });
}

fn runQueryLoop(self: *const Hnsw, gpa: std.mem.Allocator, query: []const u8, ef: usize, visited: *QueryVisited, cands: *MaxHeap, results: *MinHeap) !void {
    while (cands.pop()) |cur| {
        if (results.count() >= ef and cmpMax({}, cur, results.peek().?) == .gt) break;
        const adj = adjConst(self, cur.node, 0);
        for (adj, 0..) |nb, k| {
            if (k + 1 < adj.len) @prefetch(rowSlice(self, adj[k + 1]).ptr, .{ .rw = .read, .locality = 1, .cache = .data });
            if (try visited.testAndSet(gpa, nb)) continue;
            try considerCand(self, gpa, query, nb, ef, cands, results);
        }
    }
}

inline fn considerCand(self: *const Hnsw, gpa: std.mem.Allocator, query: []const u8, nb: u32, ef: usize, cands: *MaxHeap, results: *MinHeap) !void {
    const c = Cand{ .node = nb, .id = self.ids.items[nb], .score = try rowSimilarity(self, query, rowSlice(self, nb)) };
    if (results.count() >= ef and cmpMax({}, c, results.peek().?) != .lt) return;
    try cands.push(gpa, c);
    try results.push(gpa, c);
    if (results.count() > ef) _ = results.pop();
}

fn greedyLayer(self: *const Hnsw, query: []const u8, start: u32, layer: usize) types.Error!u32 {
    var best = Cand{ .node = start, .id = self.ids.items[start], .score = try rowSimilarity(self, query, rowSlice(self, start)) };
    while (true) {
        var next = best;
        for (adjConst(self, best.node, layer)) |nb| {
            const c = Cand{ .node = nb, .id = self.ids.items[nb], .score = try rowSimilarity(self, query, rowSlice(self, nb)) };
            if (cmpMax({}, c, next) == .lt) next = c;
        }
        if (next.node == best.node) return best.node;
        best = next;
    }
}

fn connectAtLayer(self: *Hnsw, gpa: std.mem.Allocator, node: u32, layer: usize) !void {
    const cap = capLayer(self.params.m, layer);
    try selectHeuristic(self, gpa, self.scratch.found.items, node, cap);
    const dst = adjBufMut(self, node, layer);
    const n_sel = self.scratch.selected.items.len;
    @memcpy(dst.buf[0..n_sel], self.scratch.selected.items);
    dst.cnt.* = @intCast(n_sel);

    for (dst.buf[0..n_sel]) |nb| {
        const nb_adj = adjBufMut(self, nb, layer);
        const cur_len: usize = nb_adj.cnt.*;
        if (std.mem.indexOfScalar(u32, nb_adj.buf[0..cur_len], node) != null) continue;
        if (cur_len < cap) {
            nb_adj.buf[cur_len] = node;
            nb_adj.cnt.* = @intCast(cur_len + 1);
            continue;
        }
        try pruneWithExtra(self, gpa, nb, layer, cap, node);
    }
}

fn selectHeuristic(self: *Hnsw, gpa: std.mem.Allocator, cands: []const Cand, skip: u32, max_m: usize) !void {
    const out = &self.scratch.selected;
    const pruned = &self.scratch.pruned;
    out.clearRetainingCapacity();
    pruned.clearRetainingCapacity();
    for (cands) |c| {
        if (out.items.len >= max_m) break;
        if (c.node == skip) continue;
        const blocked = try isCloserToSelected(self, rowSlice(self, c.node), c.score, out.items);
        if (blocked) try pruned.append(gpa, c.node) else try out.append(gpa, c.node);
    }
    for (pruned.items) |n| {
        if (out.items.len >= max_m) break;
        try out.append(gpa, n);
    }
}

fn isCloserToSelected(self: *const Hnsw, row: []const u8, base_sim: f32, chosen: []const u32) types.Error!bool {
    for (chosen) |sel| {
        if (try rowSimilarity(self, row, rowSlice(self, sel)) > base_sim) return true;
    }
    return false;
}

fn pruneWithExtra(self: *Hnsw, gpa: std.mem.Allocator, node: u32, layer: usize, cap: usize, extra: u32) !void {
    const scored = &self.scratch.scored;
    scored.clearRetainingCapacity();
    const base_row = rowSlice(self, node);
    const existing = adjConst(self, node, layer);
    try scored.ensureTotalCapacity(gpa, existing.len + 1);
    for (existing) |nb| {
        scored.appendAssumeCapacity(.{ .node = nb, .id = self.ids.items[nb], .score = try rowSimilarity(self, base_row, rowSlice(self, nb)) });
    }
    scored.appendAssumeCapacity(.{ .node = extra, .id = self.ids.items[extra], .score = try rowSimilarity(self, base_row, rowSlice(self, extra)) });
    std.sort.pdq(Cand, scored.items, {}, candLessThan);
    try selectHeuristic(self, gpa, scored.items, node, cap);
    const dst = adjBufMut(self, node, layer);
    const keep = self.scratch.selected.items.len;
    @memcpy(dst.buf[0..keep], self.scratch.selected.items);
    dst.cnt.* = @intCast(keep);
}

fn cmpMax(_: void, a: Cand, b: Cand) std.math.Order {
    if (a.score > b.score) return .lt;
    if (a.score < b.score) return .gt;
    return std.math.order(a.id, b.id);
}

fn cmpMin(_: void, a: Cand, b: Cand) std.math.Order {
    if (a.score < b.score) return .lt;
    if (a.score > b.score) return .gt;
    return std.math.order(b.id, a.id);
}

fn candLessThan(_: void, a: Cand, b: Cand) bool {
    return cmpMax({}, a, b) == .lt;
}
