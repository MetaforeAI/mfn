//! Immutable payload shared by metadata-only versions and retained views.
//!
//! The record is validated through a parsed JSON tree, but the tree is NOT kept: with parse_numbers
//! off every JSON number is a separate allocation, so a 384-float embedding cost about 130 KB per
//! record and capped the whole engine near 8,000 memories at the 1 GiB budget. The typed record is
//! deep-copied into its own arena (a few KB) and the tree is freed before this returns.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
pub const Shared = struct {
    budget: *Budget,
    arena: std.heap.ArenaAllocator,
    record: @import("../record.zig").Canonical,
    /// Euclidean norm of the embedding, derived once per content for cosine recall.
    norm: f64,
    references: std.atomic.Value(usize) = .init(1),
    pub const create = createShared;
    pub const retain = retainShared;
    pub const release = releaseShared;
};

fn createShared(budget: *Budget, body: []const u8) !*Shared {
    const a = budget.allocator();
    const json = @import("../protocol/json.zig");
    const Canonical = @import("../record.zig").Canonical;
    const validated = blk: {
        const tree = try json.parse(a, body);
        defer tree.deinit();
        const parsed = try json.typed(Canonical, tree.arena.allocator(), tree.value);
        try parsed.validate();
        if (parsed.provenance.layer != 1) return error.ForeignRecord;
        var arena = std.heap.ArenaAllocator.init(a);
        errdefer arena.deinit();
        break :blk .{ .record = try @import("../protocol/clone.zig").deep(Canonical, arena.allocator(), parsed), .arena = arena };
    };
    errdefer validated.arena.deinit();
    const norm = try @import("../vectors.zig").norm(validated.record.memory.embedding.values);
    const self = try a.create(Shared);
    self.* = .{ .budget = budget, .arena = validated.arena, .record = validated.record, .norm = norm };
    budget.retain();
    return self;
}

fn retainShared(self: *Shared) void {
    _ = self.references.fetchAdd(1, .monotonic);
}
fn releaseShared(self: *Shared) void {
    if (self.references.fetchSub(1, .acq_rel) != 1) return;
    const budget = self.budget;
    self.arena.deinit();
    budget.allocator().destroy(self);
    budget.release();
}
