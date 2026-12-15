//! Durable per-pool, per-session occurrence order and session head.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
const Node = @import("node.zig").Node;
const payload = @import("../protocol/payload.zig");
const record = @import("../record.zig");

pub const max_per_session: usize = 64;
pub const max_sessions: usize = 4096;

pub const Occurrence = struct {
    session_seq: u64,
    outbox_seq: u64,
    experience_id: []const u8,
    operation_id: []const u8,
    occurred_at_us: u64,
    memory_ids: []const []const u8,
    previous: []const []const u8,
};

pub const SessionRecord = struct {
    kind: payload.SessionKind,
    id: []u8,
    key: []u8,
    head_seq: u64 = 0,
    stamp: u64 = 0,
    recent: std.ArrayList(Occurrence) = .empty,
};

pub const PreparedAppend = struct {
    entry: ?Occurrence = null,
    created: ?*SessionRecord = null,
    existing: ?*SessionRecord = null,

    pub fn abort(self: *PreparedAppend, b: *Budget) void {
        const a = b.allocator();
        if (self.entry) |item| freeOccurrence(a, item);
        if (self.created) |rec| freeSession(a, rec);
        self.* = .{};
    }
};

pub const PreparedSession = struct {
    created: ?*SessionRecord = null,

    pub fn abort(self: *PreparedSession, b: *Budget) void {
        if (self.created) |rec| freeSession(b.allocator(), rec);
        self.* = .{};
    }
};

pub const Log = struct {
    sessions: std.StringHashMapUnmanaged(*SessionRecord) = .empty,
    next_stamp: u64 = 1,

    pub const deinit = destroy;
    pub const headSeq = implHeadSeq;
    pub const recentCopy = implRecentCopy;
    pub const findByOperation = implFindByOperation;
    pub const resolvePrevious = implResolvePrevious;
    pub const prepareAppend = implPrepareAppend;
    pub const applyAppend = implApplyAppend;
    pub const prepareRestore = implPrepareRestore;
    pub const applyRestore = implApplyRestore;
};

pub fn sessionKey(buffer: []u8, session: payload.Session) ![]const u8 {
    return std.fmt.bufPrint(buffer, "{s}\x00{s}", .{ @tagName(session.kind), session.id });
}

fn destroy(self: *Log, b: *Budget) void {
    const a = b.allocator();
    var it = self.sessions.valueIterator();
    while (it.next()) |rec| freeSession(a, rec.*);
    self.sessions.deinit(a);
    self.* = .{};
}

fn implHeadSeq(self: *const Log, session: payload.Session) u64 {
    var buf: [144]u8 = undefined;
    const key = sessionKey(&buf, session) catch return 0;
    const rec = self.sessions.get(key) orelse return 0;
    return rec.head_seq;
}

fn implRecentCopy(self: *const Log, a: std.mem.Allocator, session: payload.Session, limit: usize) ![]Occurrence {
    var buf: [144]u8 = undefined;
    const key = try sessionKey(&buf, session);
    const rec = self.sessions.get(key) orelse return try a.alloc(Occurrence, 0);
    const total = rec.recent.items.len;
    const count = @min(total, limit);
    const start = total - count;
    const out = try a.alloc(Occurrence, count);
    var built: usize = 0;
    errdefer {
        for (out[0..built]) |item| freeOccurrence(a, item);
        a.free(out);
    }
    for (rec.recent.items[start..], 0..) |item, idx| {
        out[idx] = try cloneOccurrence(a, item);
        built = idx + 1;
    }
    return out;
}

fn implFindByOperation(self: *const Log, operation_id: []const u8) ?Occurrence {
    var it = self.sessions.valueIterator();
    while (it.next()) |rec| {
        if (findInRecent(rec.*.recent.items, operation_id)) |found| return found;
    }
    return null;
}

fn findInRecent(items: []const Occurrence, operation_id: []const u8) ?Occurrence {
    var i = items.len;
    while (i > 0) {
        i -= 1;
        if (std.mem.eql(u8, items[i].operation_id, operation_id)) return items[i];
    }
    return null;
}

fn implResolvePrevious(
    self: *const Log,
    records: *const std.AutoHashMapUnmanaged(u64, *Node),
    session: payload.Session,
    explicit_pred: ?[]const u8,
    arriving: []const payload.Put,
    now_us: u64,
    a: std.mem.Allocator,
) ![]const []const u8 {
    var buf: [144]u8 = undefined;
    const key = try sessionKey(&buf, session);
    const rec = self.sessions.get(key);
    if (explicit_pred) |pred| return resolveExplicit(rec, records, pred, arriving, now_us, a);
    return resolveAuto(rec, records, arriving, now_us, a);
}

fn resolveExplicit(
    rec: ?*SessionRecord,
    records: *const std.AutoHashMapUnmanaged(u64, *Node),
    pred: []const u8,
    arriving: []const payload.Put,
    now_us: u64,
    a: std.mem.Allocator,
) ![]const []const u8 {
    if (inArriving(arriving, pred) or !isLive(records, pred, now_us)) return try a.alloc([]const u8, 0);
    if (rec) |session_rec| {
        if (lastOfSession(session_rec)) |latest| {
            if (std.mem.eql(u8, latest, pred)) return resolveAuto(session_rec, records, arriving, now_us, a);
        }
    }
    const out = try a.alloc([]const u8, 1);
    out[0] = try a.dupe(u8, pred);
    return out;
}

fn resolveAuto(
    rec: ?*SessionRecord,
    records: *const std.AutoHashMapUnmanaged(u64, *Node),
    arriving: []const payload.Put,
    now_us: u64,
    a: std.mem.Allocator,
) ![]const []const u8 {
    const session_rec = rec orelse return try a.alloc([]const u8, 0);
    const latest = lastOfSession(session_rec) orelse return try a.alloc([]const u8, 0);
    if (inArriving(arriving, latest) or !isLive(records, latest, now_us)) return try a.alloc([]const u8, 0);
    const items = session_rec.recent.items;
    const start = items.len -| 3;
    var collected: [3][]const u8 = undefined;
    var count: usize = 0;
    for (items[start..]) |occ| {
        const tail = lastOf(occ) orelse continue;
        if (!isLive(records, tail, now_us) or inArriving(arriving, tail) or hasSlice(collected[0..count], tail)) continue;
        collected[count] = tail;
        count += 1;
    }
    const out = try a.alloc([]const u8, count);
    for (collected[0..count], 0..) |id, idx| out[idx] = try a.dupe(u8, id);
    return out;
}

fn lastOfSession(rec: *const SessionRecord) ?[]const u8 {
    if (rec.recent.items.len == 0) return null;
    return lastOf(rec.recent.items[rec.recent.items.len - 1]);
}

fn lastOf(occ: Occurrence) ?[]const u8 {
    if (occ.memory_ids.len == 0) return null;
    return occ.memory_ids[occ.memory_ids.len - 1];
}

fn isLive(records: *const std.AutoHashMapUnmanaged(u64, *Node), id_str: []const u8, now_us: u64) bool {
    const id = record.positive(id_str) catch return false;
    const node = records.get(id) orelse return false;
    const ret = node.record.memory.retention;
    return ret.pinned or ret.expires_at_us == null or ret.expires_at_us.? > now_us;
}

fn inArriving(arriving: []const payload.Put, id_str: []const u8) bool {
    for (arriving) |item| if (std.mem.eql(u8, item.memory_id, id_str)) return true;
    return false;
}

fn hasSlice(items: []const []const u8, needle: []const u8) bool {
    for (items) |item| if (std.mem.eql(u8, item, needle)) return true;
    return false;
}

fn implPrepareAppend(self: *Log, b: *Budget, session: payload.Session, occ: Occurrence) !PreparedAppend {
    const a = b.allocator();
    var buf: [144]u8 = undefined;
    const key = try sessionKey(&buf, session);
    const cloned = try cloneOccurrence(a, occ);
    errdefer freeOccurrence(a, cloned);
    if (self.sessions.get(key)) |existing| {
        try existing.recent.ensureUnusedCapacity(a, 1);
        return .{ .entry = cloned, .existing = existing };
    }
    const created = try createSession(a, session, key, 1);
    errdefer freeSession(a, created);
    try self.sessions.ensureUnusedCapacity(a, 1);
    return .{ .entry = cloned, .created = created };
}

fn implApplyAppend(self: *Log, b: *Budget, prepared: *PreparedAppend) void {
    const a = b.allocator();
    const entry = prepared.entry orelse return;
    prepared.entry = null;
    const target = if (prepared.created) |created| blk: {
        prepared.created = null;
        self.sessions.putAssumeCapacity(created.key, created);
        break :blk created;
    } else prepared.existing.?;
    prepared.existing = null;
    if (entry.session_seq > target.head_seq) target.head_seq = entry.session_seq;
    target.stamp = self.next_stamp;
    self.next_stamp += 1;
    target.recent.appendAssumeCapacity(entry);
    trimRecent(a, target);
    evictOldest(self, a, target);
}

fn implPrepareRestore(self: *Log, b: *Budget, session: payload.Session, head_seq: u64, recent: []const Occurrence) !PreparedSession {
    const a = b.allocator();
    var buf: [144]u8 = undefined;
    const key = try sessionKey(&buf, session);
    const keep_count = @min(recent.len, max_per_session);
    const start = recent.len - keep_count;
    const created = try createSession(a, session, key, keep_count);
    errdefer freeSession(a, created);
    created.head_seq = head_seq;
    for (recent[start..]) |item| created.recent.appendAssumeCapacity(try cloneOccurrence(a, item));
    try self.sessions.ensureUnusedCapacity(a, 1);
    return .{ .created = created };
}

fn implApplyRestore(self: *Log, b: *Budget, prepared: *PreparedSession) void {
    const a = b.allocator();
    const created = prepared.created orelse return;
    prepared.created = null;
    created.stamp = self.next_stamp;
    self.next_stamp += 1;
    if (self.sessions.getEntry(created.key)) |entry| {
        const old = entry.value_ptr.*;
        entry.key_ptr.* = created.key;
        entry.value_ptr.* = created;
        freeSession(a, old);
    } else {
        self.sessions.putAssumeCapacity(created.key, created);
    }
    evictOldest(self, a, created);
}

fn createSession(a: std.mem.Allocator, session: payload.Session, key: []const u8, capacity: usize) !*SessionRecord {
    const rec = try a.create(SessionRecord);
    errdefer a.destroy(rec);
    const owned_id = try a.dupe(u8, session.id);
    errdefer a.free(owned_id);
    const owned_key = try a.dupe(u8, key);
    errdefer a.free(owned_key);
    rec.* = .{ .kind = session.kind, .id = owned_id, .key = owned_key };
    try rec.recent.ensureUnusedCapacity(a, capacity);
    return rec;
}

fn trimRecent(a: std.mem.Allocator, rec: *SessionRecord) void {
    while (rec.recent.items.len > max_per_session) {
        freeOccurrence(a, rec.recent.orderedRemove(0));
    }
}

fn evictOldest(self: *Log, a: std.mem.Allocator, protect: *SessionRecord) void {
    while (self.sessions.count() > max_sessions) {
        const victim = oldestSession(self, protect) orelse return;
        _ = self.sessions.remove(victim.key);
        freeSession(a, victim);
    }
}

fn oldestSession(self: *Log, protect: *SessionRecord) ?*SessionRecord {
    var best: ?*SessionRecord = null;
    var it = self.sessions.valueIterator();
    while (it.next()) |rec| {
        if (rec.* == protect) continue;
        if (best == null or rec.*.stamp < best.?.stamp) best = rec.*;
    }
    return best;
}

pub fn cloneOccurrence(a: std.mem.Allocator, item: Occurrence) !Occurrence {
    const exp_id = try a.dupe(u8, item.experience_id);
    errdefer a.free(exp_id);
    const op_id = try a.dupe(u8, item.operation_id);
    errdefer a.free(op_id);
    const mems = try cloneStrings(a, item.memory_ids);
    errdefer freeStrings(a, mems);
    const prev = try cloneStrings(a, item.previous);
    return .{
        .session_seq = item.session_seq,
        .outbox_seq = item.outbox_seq,
        .experience_id = exp_id,
        .operation_id = op_id,
        .occurred_at_us = item.occurred_at_us,
        .memory_ids = mems,
        .previous = prev,
    };
}

pub fn freeOccurrence(a: std.mem.Allocator, item: Occurrence) void {
    a.free(item.experience_id);
    a.free(item.operation_id);
    freeStrings(a, item.memory_ids);
    freeStrings(a, item.previous);
}

fn freeSession(a: std.mem.Allocator, rec: *SessionRecord) void {
    for (rec.recent.items) |item| freeOccurrence(a, item);
    rec.recent.deinit(a);
    a.free(rec.id);
    a.free(rec.key);
    a.destroy(rec);
}

pub fn cloneStrings(a: std.mem.Allocator, src: []const []const u8) ![]const []const u8 {
    const out = try a.alloc([]const u8, src.len);
    var built: usize = 0;
    errdefer {
        for (out[0..built]) |s| a.free(s);
        a.free(out);
    }
    for (src, 0..) |s, idx| {
        out[idx] = try a.dupe(u8, s);
        built = idx + 1;
    }
    return out;
}

pub fn freeStrings(a: std.mem.Allocator, items: []const []const u8) void {
    for (items) |s| a.free(s);
    a.free(items);
}
