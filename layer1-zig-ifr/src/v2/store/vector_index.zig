//! Derived per-pool in-RAM HNSW vector accelerator (full-dim normalized i8_scaled).
//! Lazily promoted above `threshold`; degrades cleanly to exact linear scan on error.
const std = @import("std");
const Allocator = std.mem.Allocator;
const Budget = @import("budget.zig").Budget;
const Node = @import("node.zig").Node;
const hnsw = @import("../manifold/hnsw.zig");
const simd = @import("../manifold/simd.zig");
const quant = @import("../manifold/quant.zig");

pub const default_exact_threshold: usize = 2048;
pub const Hit = hnsw.Hit;
const RecordMap = std.AutoHashMapUnmanaged(u64, *Node);
const stack_dim: usize = 1024;
const scale_bytes: usize = 4;

pub const Index = struct {
    dim: u16 = 0,
    threshold: usize = default_exact_threshold,
    graph: ?hnsw.Hnsw = null,
    live_indexed: usize = 0,
    dead_count: usize = 0,
    degraded: bool = false,

    pub fn deinit(self: *Index, b: *Budget) void {
        self.clear(b);
        self.degraded = false;
    }

    pub fn clear(self: *Index, b: *Budget) void {
        if (self.graph) |*g| g.deinit(b.allocator());
        self.graph = null;
        self.live_indexed = 0;
        self.dead_count = 0;
    }

    pub fn ready(self: *const Index, live_count: usize) bool {
        return !self.degraded and self.graph != null and live_count > self.threshold;
    }

    pub const onPut = implOnPut;
    pub const onRemove = implOnRemove;
    pub const compactAfterDemote = implCompactAfterDemote;
    pub const rebuild = implRebuild;
    pub const searchCandidates = implSearchCandidates;
};

const ScratchRow = struct {
    stack_norm: [stack_dim]f32 = undefined,
    stack_row: [scale_bytes + stack_dim]u8 = undefined,
    heap_norm: ?[]f32 = null,
    heap_row: ?[]u8 = null,
    dim: usize,

    fn init(a: Allocator, dim: usize) Allocator.Error!ScratchRow {
        var self: ScratchRow = .{ .dim = dim };
        if (dim > stack_dim) {
            self.heap_norm = try a.alloc(f32, dim);
            errdefer a.free(self.heap_norm.?);
            self.heap_row = try a.alloc(u8, scale_bytes + dim);
        }
        return self;
    }

    fn deinit(self: *ScratchRow, a: Allocator) void {
        if (self.heap_norm) |buf| a.free(buf);
        if (self.heap_row) |buf| a.free(buf);
    }

    fn encode(self: *ScratchRow, values: []const f32) ![]const u8 {
        if (values.len != self.dim) return error.InvalidArg;
        const norm_buf = self.heap_norm orelse self.stack_norm[0..self.dim];
        const row_buf = self.heap_row orelse self.stack_row[0 .. scale_bytes + self.dim];
        @memcpy(norm_buf, values);
        _ = simd.normalizeInPlace(norm_buf);
        try quant.quantizeI8Row(norm_buf, row_buf);
        return row_buf;
    }
};

fn fail(self: *Index, b: *Budget) void {
    self.clear(b);
    self.degraded = true;
}

fn needsCompact(self: *const Index, g: *const hnsw.Hnsw) bool {
    return self.dead_count * 4 >= g.len();
}

fn implOnPut(self: *Index, b: *Budget, node: *const Node, records: *const RecordMap, replaced: bool) void {
    if (self.degraded or self.dim == 0) return;
    if (self.graph == null) {
        if (records.count() > self.threshold) self.rebuild(b, records);
        return;
    }
    const g = &self.graph.?;
    if (replaced) self.dead_count += 1 else self.live_indexed += 1;
    if (needsCompact(self, g)) {
        self.rebuild(b, records);
        return;
    }
    insertOne(b.allocator(), g, node) catch fail(self, b);
}

fn implOnRemove(self: *Index, b: *Budget, records: *const RecordMap) void {
    const g = &(self.graph orelse return);
    if (records.count() == 0 or records.count() < self.threshold / 2) {
        self.clear(b);
        return;
    }
    self.dead_count += 1;
    self.live_indexed -|= 1;
    if (needsCompact(self, g)) self.rebuild(b, records);
}

fn implCompactAfterDemote(self: *Index, b: *Budget, records: *const RecordMap) void {
    if (self.graph == null) return;
    if (records.count() == 0 or records.count() <= self.threshold) {
        self.clear(b);
        return;
    }
    if (self.dead_count > 0) self.rebuild(b, records);
}

fn implRebuild(self: *Index, b: *Budget, records: *const RecordMap) void {
    if (self.degraded or self.dim == 0) return;
    const a = b.allocator();
    const fresh = buildGraph(a, self.dim, records) catch {
        fail(self, b);
        return;
    };
    if (self.graph) |*old| old.deinit(a);
    self.graph = fresh;
    self.live_indexed = records.count();
    self.dead_count = 0;
}

fn buildGraph(a: Allocator, dim: u16, records: *const RecordMap) !hnsw.Hnsw {
    var fresh = hnsw.Hnsw.init(.{ .dim = dim, .metric = .i8_scaled });
    errdefer fresh.deinit(a);
    try fresh.ensureTotalCapacity(a, records.count());
    var scratch = try ScratchRow.init(a, dim);
    defer scratch.deinit(a);
    var it = records.valueIterator();
    while (it.next()) |node_ptr| {
        const node = node_ptr.*;
        const row = try scratch.encode(node.record.memory.embedding.values);
        try fresh.insert(a, node.id, row);
    }
    fresh.shrinkScratch(a);
    return fresh;
}

fn insertOne(a: Allocator, g: *hnsw.Hnsw, node: *const Node) !void {
    var scratch = try ScratchRow.init(a, g.params.dim);
    defer scratch.deinit(a);
    const row = try scratch.encode(node.record.memory.embedding.values);
    try g.insert(a, node.id, row);
}

fn implSearchCandidates(
    self: *const Index,
    a: Allocator,
    query: []const f32,
    limit: usize,
    out: *std.ArrayListUnmanaged(hnsw.Hit),
) Allocator.Error!bool {
    if (self.degraded or query.len != self.dim) return false;
    const g = &(self.graph orelse return false);
    if (g.len() == 0) return false;
    var scratch = try ScratchRow.init(a, self.dim);
    defer scratch.deinit(a);
    const q_row = scratch.encode(query) catch return false;
    const cand_k = @min(g.len(), @max(@as(usize, 64), limit * 8));
    const ef: u16 = @intCast(@min(@as(usize, 512), @max(@as(usize, 128), cand_k)));
    g.search(a, q_row, cand_k, ef, out) catch |err| switch (err) {
        error.OutOfMemory => return error.OutOfMemory,
        else => return false,
    };
    return true;
}
