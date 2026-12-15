//! Hold the registry lock from preparation through journal-backed apply.
const std = @import("std");
const State = @import("state.zig").Registry;
const Pool = @import("pool.zig").Pool;
const Node = @import("node.zig").Node;
const payload = @import("../protocol/payload.zig");
const occ = @import("occurrence.zig");
const ob = @import("outbox.zig");
const exp = @import("transaction_experience.zig");
const tz = @import("transaction_zone.zig");
const zone = @import("zone.zig");
const proto_zone = @import("../protocol/zone.zig");
const record = @import("../record.zig");

pub const Removal = struct { pool: *Pool, id: u64 };
pub const Insertion = struct { pool: *Pool, node: *Node, lexical: @import("lexical.zig").PreparedDoc = .{} };
pub const PoolPutChange = struct {
    created: ?*Pool = null,
    existing: ?*Pool = null,
    key: ?[]u8 = null,
    pool_id: []const u8,
    incarnation: u64,
};
pub const PoolDeleteChange = struct {
    pool: ?*Pool = null,
    key: ?[]u8 = null,
    pool_id: []const u8,
    incarnation: u64,
};
pub const PoolIncarnationChange = struct {
    key: ?[]u8 = null,
    pool_id: []const u8,
    incarnation: u64,
};
pub const Change = union(enum) {
    none,
    pool_put: PoolPutChange,
    pool_delete: PoolDeleteChange,
    pool_incarnation: PoolIncarnationChange,
    put: Insertion,
    remove: Removal,
    experience: exp.ExperienceChange,
    session_restore: exp.SessionRestoreChange,
    outbox_entry: ob.PreparedPush,
    outbox_ack: u64,
    outbox_meta: exp.OutboxMetaChange,
    zone_demote: tz.ZoneDemoteChange,
    zone_promote: tz.ZonePromoteChange,
    zone_warm_restore: tz.ZoneWarmRestoreChange,
    zone_cold_restore: tz.ZoneColdRestoreChange,
};

pub const Transaction = struct {
    registry: *State,
    deadline_ns: i128,
    change: ?Change = null,
    pub const preparePool = implPreparePool;
    pub const preparePoolIncarnation = implPreparePoolWithIncarnation;
    pub const preparePut = implPreparePut;
    pub const prepareDelete = implPrepareDelete;
    pub const preparePoolDelete = implPreparePoolDelete;
    pub const preparePoolDeleteIncarnation = implPreparePoolDeleteWithIncarnation;
    pub const prepareIncarnationRestore = implPrepareIncarnationRestore;
    pub const prepareExperience = implPrepareExperience;
    pub const prepareSessionRestore = implPrepareSessionRestore;
    pub const prepareOutboxEntry = implPrepareOutboxEntry;
    pub const prepareOutboxAck = implPrepareOutboxAck;
    pub const prepareOutboxMeta = implPrepareOutboxMeta;
    pub const prepareZoneDemote = implPrepareZoneDemote;
    pub const prepareZonePromote = implPrepareZonePromote;
    pub const prepareZoneWarmRestore = implPrepareZoneWarmRestore;
    pub const prepareZoneColdRestore = implPrepareZoneColdRestore;
    pub const apply = implApply;
    pub const deinit = finish;
};

fn check(self: *Transaction) !void {
    if (self.change != null) return error.AlreadyPrepared;
    if (@import("../../platform/time.zig").nanoTimestamp() >= self.deadline_ns) return error.Deadline;
}

fn implPreparePool(self: *Transaction, id: []const u8, input: payload.Pool) !void {
    const inc = self.registry.nextIncarnation(id);
    try implPreparePoolWithIncarnation(self, id, input, inc);
}

fn implPreparePoolWithIncarnation(self: *Transaction, id: []const u8, input: payload.Pool, incarnation: u64) !void {
    const budget = self.registry.budget;
    budget.beginPreparation(); // Caller holds the registry's exclusive gate.
    preparePoolChange(self, id, input, incarnation) catch |err| return budget.classify(err);
}

fn preparePoolChange(self: *Transaction, id: []const u8, input: payload.Pool, incarnation: u64) !void {
    try check(self);
    try @import("../validation.zig").poolId(id);
    try input.validate();
    const state = self.registry;
    const key = try exp.prepareIncarnationKey(state, id);
    errdefer if (key) |owned| state.budget.allocator().free(owned);
    if (state.pools.get(id)) |pool| {
        if (!pool.matches(input)) return error.PoolConflict;
        self.change = .{ .pool_put = .{ .existing = pool, .key = key, .pool_id = id, .incarnation = incarnation } };
        return;
    }
    const pool = try Pool.create(state.budget, id, input);
    errdefer pool.deinit(state.budget);
    pool.incarnation = incarnation;
    try state.pools.ensureUnusedCapacity(state.budget.allocator(), 1);
    try check(self);
    self.change = .{ .pool_put = .{ .created = pool, .key = key, .pool_id = id, .incarnation = incarnation } };
}

fn implPreparePut(self: *Transaction, pool_id: []const u8, canonical: []const u8) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    preparePutChange(self, pool_id, canonical) catch |err| return budget.classify(err);
}

fn preparePutChange(self: *Transaction, pool_id: []const u8, canonical: []const u8) !void {
    try check(self);
    const pool = try findPool(self, pool_id);
    const node = try Node.create(self.registry.budget, canonical);
    errdefer node.release();
    try pool.reserve(self.registry.budget, node);
    var lex = try pool.lexical.prepareOne(self.registry.budget, node, pool.records.contains(node.id));
    errdefer lex.abort(self.registry.budget);
    try check(self);
    self.change = .{ .put = .{ .pool = pool, .node = node, .lexical = lex } };
}

fn implPrepareDelete(self: *Transaction, pool_id: []const u8, id: u64) !void {
    try check(self);
    if (id == 0) return error.InvalidMemory;
    try @import("../validation.zig").poolId(pool_id);
    self.change = if (self.registry.pools.get(pool_id)) |pool|
        .{ .remove = .{ .pool = pool, .id = id } }
    else
        .none;
}

fn implPreparePoolDelete(self: *Transaction, pool_id: []const u8) !void {
    const inc = self.registry.nextIncarnation(pool_id);
    try implPreparePoolDeleteWithIncarnation(self, pool_id, inc);
}

fn implPreparePoolDeleteWithIncarnation(self: *Transaction, pool_id: []const u8, incarnation: u64) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    preparePoolDeleteChange(self, pool_id, incarnation) catch |err| return budget.classify(err);
}

fn preparePoolDeleteChange(self: *Transaction, pool_id: []const u8, incarnation: u64) !void {
    try check(self);
    try @import("../validation.zig").poolId(pool_id);
    const key = try exp.prepareIncarnationKey(self.registry, pool_id);
    errdefer if (key) |owned| self.registry.budget.allocator().free(owned);
    const next_inc = if (incarnation > 0) incarnation else self.registry.nextIncarnation(pool_id);
    self.change = .{ .pool_delete = .{
        .pool = self.registry.pools.get(pool_id),
        .key = key,
        .pool_id = pool_id,
        .incarnation = next_inc,
    } };
}

fn implPrepareIncarnationRestore(self: *Transaction, pool_id: []const u8, incarnation: u64) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareIncarnationRestoreChange(self, pool_id, incarnation) catch |err| return budget.classify(err);
}

fn prepareIncarnationRestoreChange(self: *Transaction, pool_id: []const u8, incarnation: u64) !void {
    try check(self);
    try @import("../validation.zig").poolId(pool_id);
    const key = try exp.prepareIncarnationKey(self.registry, pool_id);
    self.change = .{ .pool_incarnation = .{ .key = key, .pool_id = pool_id, .incarnation = incarnation } };
}

fn implPrepareExperience(
    self: *Transaction,
    pool_id: []const u8,
    bodies: []const []const u8,
    session: payload.Session,
    occ_item: occ.Occurrence,
    outbox_item: ob.Entry,
) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareExperienceChange(self, pool_id, bodies, session, occ_item, outbox_item) catch |err| return budget.classify(err);
}

fn prepareExperienceChange(
    self: *Transaction,
    pool_id: []const u8,
    bodies: []const []const u8,
    session: payload.Session,
    occ_item: occ.Occurrence,
    outbox_item: ob.Entry,
) !void {
    try check(self);
    const pool = try findPool(self, pool_id);
    var staged = try exp.prepareExperience(self.registry, pool, bodies, session, occ_item, outbox_item);
    errdefer exp.abortExperience(self.registry.budget, &staged);
    try check(self);
    self.change = .{ .experience = staged };
}

fn implPrepareSessionRestore(self: *Transaction, pool_id: []const u8, session: payload.Session, head_seq: u64, recent: []const occ.Occurrence) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareSessionRestoreChange(self, pool_id, session, head_seq, recent) catch |err| return budget.classify(err);
}

fn prepareSessionRestoreChange(self: *Transaction, pool_id: []const u8, session: payload.Session, head_seq: u64, recent: []const occ.Occurrence) !void {
    try check(self);
    const pool = self.registry.pools.get(pool_id) orelse {
        self.change = .none;
        return;
    };
    const staged = try pool.occurrences.prepareRestore(self.registry.budget, session, head_seq, recent);
    self.change = .{ .session_restore = .{ .pool = pool, .session = staged } };
}

fn implPrepareOutboxEntry(self: *Transaction, item: ob.Entry) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareOutboxEntryChange(self, item) catch |err| return budget.classify(err);
}

fn prepareOutboxEntryChange(self: *Transaction, item: ob.Entry) !void {
    try check(self);
    const staged = try self.registry.outbox.preparePush(self.registry.budget, item);
    self.change = .{ .outbox_entry = staged };
}

fn implPrepareOutboxAck(self: *Transaction, up_to_seq: u64) !void {
    try check(self);
    self.change = .{ .outbox_ack = up_to_seq };
}

fn implPrepareOutboxMeta(self: *Transaction, acked_seq: u64, next_seq: u64) !void {
    try check(self);
    self.change = .{ .outbox_meta = .{ .acked_seq = acked_seq, .next_seq = next_seq } };
}

fn implPrepareZoneDemote(self: *Transaction, pool_id: []const u8, target_zone: proto_zone.TargetZone, demoted_at_us: u64, specs: []const tz.DemoteSpec) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareZoneDemoteChange(self, pool_id, target_zone, demoted_at_us, specs) catch |err| return budget.classify(err);
}

fn prepareZoneDemoteChange(self: *Transaction, pool_id: []const u8, target_zone: proto_zone.TargetZone, demoted_at_us: u64, specs: []const tz.DemoteSpec) !void {
    try check(self);
    const pool = try findPool(self, pool_id);
    var staged = try tz.prepareZoneDemote(self.registry, pool, target_zone, demoted_at_us, specs);
    errdefer tz.abortZoneDemote(self.registry.budget, &staged);
    try check(self);
    self.change = .{ .zone_demote = staged };
}

fn implPrepareZonePromote(self: *Transaction, pool_id: []const u8, bodies: []const []const u8) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareZonePromoteChange(self, pool_id, bodies) catch |err| return budget.classify(err);
}

fn prepareZonePromoteChange(self: *Transaction, pool_id: []const u8, bodies: []const []const u8) !void {
    try check(self);
    const pool = try findPool(self, pool_id);
    var staged = try tz.prepareZonePromote(self.registry, pool, bodies);
    errdefer tz.abortZonePromote(self.registry.budget, &staged);
    try check(self);
    self.change = .{ .zone_promote = staged };
}

fn implPrepareZoneWarmRestore(self: *Transaction, pool_id: []const u8, rec: record.Canonical, demoted_at_us: u64) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareZoneWarmRestoreChange(self, pool_id, rec, demoted_at_us) catch |err| return budget.classify(err);
}

fn prepareZoneWarmRestoreChange(self: *Transaction, pool_id: []const u8, rec: record.Canonical, demoted_at_us: u64) !void {
    try check(self);
    const pool = try findPool(self, pool_id);
    const staged = try tz.prepareZoneWarmRestore(self.registry, pool, rec, demoted_at_us);
    self.change = .{ .zone_warm_restore = staged };
}

fn implPrepareZoneColdRestore(self: *Transaction, pool_id: []const u8, id: u64, tags: []const []const u8, occurred_at_us: u64, sha: [32]u8, peers: []const []const u8, demoted_at_us: u64) !void {
    const budget = self.registry.budget;
    budget.beginPreparation();
    prepareZoneColdRestoreChange(self, pool_id, id, tags, occurred_at_us, sha, peers, demoted_at_us) catch |err| return budget.classify(err);
}

fn prepareZoneColdRestoreChange(self: *Transaction, pool_id: []const u8, id: u64, tags: []const []const u8, occurred_at_us: u64, sha: [32]u8, peers: []const []const u8, demoted_at_us: u64) !void {
    try check(self);
    const pool = try findPool(self, pool_id);
    const staged = try tz.prepareZoneColdRestore(self.registry, pool, id, tags, occurred_at_us, sha, peers, demoted_at_us);
    self.change = .{ .zone_cold_restore = staged };
}

fn findPool(self: *Transaction, id: []const u8) !*Pool {
    try @import("../validation.zig").poolId(id);
    return self.registry.pools.get(id) orelse error.PoolNotFound;
}

fn implApply(self: *Transaction) void {
    const state = self.registry;
    var change = self.change orelse unreachable;
    self.change = null;
    switch (change) {
        .none => {},
        .pool_put => |p| applyPoolPut(state, p),
        .pool_delete => |d| applyPoolDelete(state, d),
        .pool_incarnation => |inc| exp.applyIncarnation(state, inc.key, inc.pool_id, inc.incarnation),
        .put => |*put| applyPut(state, put),
        .remove => |removal| applyRemove(state, removal),
        .experience => |*e| exp.applyExperience(state, e),
        .session_restore => |*s| s.pool.occurrences.applyRestore(state.budget, &s.session),
        .outbox_entry => |*e| state.outbox.applyPush(state.budget, e),
        .outbox_ack => |seq| state.outbox.ack(state.budget, seq),
        .outbox_meta => |m| state.outbox.restoreMeta(state.budget, m.acked_seq, m.next_seq),
        .zone_demote => |*z| tz.applyZoneDemote(state, z),
        .zone_promote => |*z| tz.applyZonePromote(state, z),
        .zone_warm_restore => |*z| tz.applyZoneWarmRestore(state, z),
        .zone_cold_restore => |*z| tz.applyZoneColdRestore(state, z),
    }
}

fn applyPut(state: *State, put: *Insertion) void {
    const was_hot = put.pool.records.contains(put.node.id);
    const was_warm = put.pool.zone.removeWarm(state.budget, put.node.id);
    _ = put.pool.zone.removeCold(state.budget, put.node.id);
    if (was_warm) if (state.data_dir) |dir| zone.disk.removeWarmFile(dir, put.pool.id, put.node.id);
    if (!was_hot and !was_warm) state.record_count += 1;
    put.pool.replace(state.budget, put.node, &put.lexical);
}

fn applyRemove(state: *State, removal: Removal) void {
    if (removal.pool.remove(state.budget, removal.id)) {
        state.record_count -= 1;
        return;
    }
    if (removal.pool.zone.removeWarm(state.budget, removal.id)) {
        if (state.data_dir) |dir| zone.disk.removeWarmFile(dir, removal.pool.id, removal.id);
        state.record_count -= 1;
        return;
    }
    _ = removal.pool.zone.removeCold(state.budget, removal.id);
}

fn applyPoolPut(state: *State, p: PoolPutChange) void {
    if (p.created) |pool| {
        state.pools.putAssumeCapacity(pool.id, pool);
    } else if (p.existing) |pool| {
        pool.incarnation = p.incarnation;
    }
    exp.applyIncarnation(state, p.key, p.pool_id, p.incarnation);
}

fn applyPoolDelete(state: *State, d: PoolDeleteChange) void {
    if (d.pool) |pool| {
        state.record_count -= pool.records.count() + pool.zone.warm.count();
        if (state.data_dir) |dir| zone.removePoolWarmFiles(dir, pool.id, &pool.zone.warm);
        _ = state.pools.remove(pool.id);
        pool.deinit(state.budget);
    }
    exp.applyIncarnation(state, d.key, d.pool_id, d.incarnation);
}

fn finish(self: *Transaction) void {
    if (self.change) |*change| abortChange(self.registry.budget, change);
    self.registry.mutex.unlock();
    self.* = undefined;
}

fn abortChange(b: *@import("budget.zig").Budget, change: *Change) void {
    const a = b.allocator();
    switch (change.*) {
        .pool_put => |p| {
            if (p.created) |pool| pool.deinit(b);
            if (p.key) |k| a.free(k);
        },
        .pool_delete => |d| if (d.key) |k| a.free(k),
        .pool_incarnation => |inc| if (inc.key) |k| a.free(k),
        .put => |*put| {
            put.lexical.abort(b);
            put.node.release();
        },
        .experience => |*e| exp.abortExperience(b, e),
        .session_restore => |*s| s.session.abort(b),
        .outbox_entry => |*e| e.abort(b),
        .zone_demote => |*z| tz.abortZoneDemote(b, z),
        .zone_promote => |*z| tz.abortZonePromote(b, z),
        .zone_warm_restore => |*z| tz.abortZoneWarmRestore(b, z),
        .zone_cold_restore => |*z| tz.abortZoneColdRestore(b, z),
        else => {},
    }
}
