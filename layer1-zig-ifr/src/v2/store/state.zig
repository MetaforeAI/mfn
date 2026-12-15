//! Canonical in-memory state shared by admission, reads and journal replay.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
const Pool = @import("pool.zig").Pool;
const Mutex = @import("../../platform/mutex.zig").Mutex;
const io = @import("../storage/io.zig");
const transaction = @import("transaction.zig");
pub const Stats = struct { pools: usize, records: usize, charged_bytes: usize, maximum_bytes: usize, gets: u64, searches: u64, matches: u64, canonical_allocation_denials: u64 };
pub const Registry = struct {
    budget: *Budget,
    mutex: Mutex = .{},
    pools: std.StringHashMapUnmanaged(*Pool) = .empty,
    pool_incarnations: std.StringHashMapUnmanaged(u64) = .empty,
    outbox: @import("outbox.zig").Outbox = .{},
    data_dir: ?io.Dir = null,
    record_count: usize = 0,
    gets: u64 = 0,
    searches: u64 = 0,
    matches: u64 = 0,
    pub const create = createRegistry;
    pub const deinit = destroy;
    pub const begin = implBegin;
    pub const stats = implStats;
    pub const currentIncarnation = implCurrentIncarnation;
    pub const nextIncarnation = implNextIncarnation;
    pub const search = @import("search.zig").search;
    pub const nearest = @import("nearest.zig").nearest;
    pub const nearestContext = @import("context_index.zig").nearest;
    pub const lexical = @import("lexical.zig").lexical;
};

fn createRegistry(a: std.mem.Allocator, limit: usize) !*Registry {
    const budget = try Budget.create(a, limit);
    errdefer budget.release();
    const self = try budget.allocator().create(Registry);
    self.* = .{ .budget = budget };
    return self;
}

fn destroy(self: *Registry) void {
    // Owner must first stop/join callers; held immutable Views may outlive it.
    const budget = self.budget;
    const a = budget.allocator();
    self.outbox.deinit(budget);
    var pools = self.pools.valueIterator();
    while (pools.next()) |pool| pool.*.deinit(budget);
    self.pools.deinit(a);
    var inc_keys = self.pool_incarnations.keyIterator();
    while (inc_keys.next()) |key| a.free(key.*);
    self.pool_incarnations.deinit(a);
    if (self.data_dir) |dir| dir.close();
    self.mutex.deinit();
    a.destroy(self);
    budget.release();
}

fn implCurrentIncarnation(self: *const Registry, pool_id: []const u8) u64 {
    if (self.pools.get(pool_id)) |pool| return pool.incarnation;
    return self.pool_incarnations.get(pool_id) orelse 0;
}

fn implNextIncarnation(self: *const Registry, pool_id: []const u8) u64 {
    return implCurrentIncarnation(self, pool_id) + 1;
}

fn implBegin(self: *Registry, deadline_ns: i128) !transaction.Transaction {
    try self.mutex.lockUntil(deadline_ns);
    return .{ .registry = self, .deadline_ns = deadline_ns };
}

fn implStats(self: *Registry, deadline_ns: i128) !Stats {
    try self.mutex.lockUntil(deadline_ns);
    defer self.mutex.unlock();
    return .{
        .pools = self.pools.count(),
        .records = self.record_count,
        .charged_bytes = self.budget.used.load(.acquire),
        .maximum_bytes = self.budget.limit,
        .gets = self.gets,
        .searches = self.searches,
        .matches = self.matches,
        .canonical_allocation_denials = self.budget.allocation_denials.load(.acquire),
    };
}
