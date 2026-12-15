//! Bounded durable reference-only outbox of committed experiences and consumer watermark.
const std = @import("std");
const Budget = @import("budget.zig").Budget;
const payload = @import("../protocol/payload.zig");
const occ = @import("occurrence.zig");

pub const default_max_entries: usize = 4096;

pub const Entry = struct {
    outbox_seq: u64,
    pool_id: []const u8,
    pool_incarnation: u64,
    experience_id: []const u8,
    operation_id: []const u8,
    intent_hash: ?[]const u8 = null,
    origin_node_id: ?[]const u8 = null,
    origin_seq: ?u64 = null,
    session: payload.Session,
    session_head: u64,
    occurred_at_us: u64,
    memory_ids: []const []const u8,
    previous: []const []const u8,

    pub const jsonStringify = stringifyEntry;
};

pub const ScanPage = struct {
    acked_seq: u64,
    next_seq: u64,
    pending: usize,
    has_more: bool,
    entries: []Entry,
};

pub const PreparedPush = struct {
    entry: ?Entry = null,

    pub fn abort(self: *PreparedPush, b: *Budget) void {
        if (self.entry) |item| freeEntry(b.allocator(), item);
        self.entry = null;
    }
};

pub const Outbox = struct {
    next_seq: u64 = 1,
    acked_seq: u64 = 0,
    max_entries: usize = default_max_entries,
    entries: std.ArrayList(Entry) = .empty,

    pub const deinit = destroy;
    pub const isFull = implIsFull;
    pub const pending = implPending;
    pub const lastAssigned = implLastAssigned;
    pub const preparePush = implPreparePush;
    pub const applyPush = implApplyPush;
    pub const ack = implAck;
    pub const restoreMeta = implRestoreMeta;
    pub const scan = implScan;
    pub const findByOperation = implFindByOperation;
};

fn destroy(self: *Outbox, b: *Budget) void {
    const a = b.allocator();
    for (self.entries.items) |item| freeEntry(a, item);
    self.entries.deinit(a);
    self.* = .{};
}

fn implIsFull(self: *const Outbox) bool {
    return self.entries.items.len >= self.max_entries;
}

fn implPending(self: *const Outbox) usize {
    return self.entries.items.len;
}

fn implLastAssigned(self: *const Outbox) u64 {
    return self.next_seq -| 1;
}

fn implPreparePush(self: *Outbox, b: *Budget, item: Entry) !PreparedPush {
    const a = b.allocator();
    const cloned = try cloneEntry(a, item);
    errdefer freeEntry(a, cloned);
    try self.entries.ensureUnusedCapacity(a, 1);
    return .{ .entry = cloned };
}

fn implApplyPush(self: *Outbox, b: *Budget, prepared: *PreparedPush) void {
    const a = b.allocator();
    const item = prepared.entry orelse return;
    prepared.entry = null;
    if (item.outbox_seq >= self.next_seq) self.next_seq = item.outbox_seq + 1;
    if (item.outbox_seq <= self.acked_seq) {
        freeEntry(a, item);
        return;
    }
    const len = self.entries.items.len;
    if (len > 0 and self.entries.items[len - 1].outbox_seq >= item.outbox_seq) {
        freeEntry(a, item);
        return;
    }
    self.entries.appendAssumeCapacity(item);
}

fn implAck(self: *Outbox, b: *Budget, up_to_seq: u64) void {
    const a = b.allocator();
    if (up_to_seq > self.acked_seq) self.acked_seq = up_to_seq;
    if (self.acked_seq >= self.next_seq) self.next_seq = self.acked_seq + 1;
    var drop_count: usize = 0;
    while (drop_count < self.entries.items.len and self.entries.items[drop_count].outbox_seq <= self.acked_seq) {
        freeEntry(a, self.entries.items[drop_count]);
        drop_count += 1;
    }
    if (drop_count == 0) return;
    const remaining = self.entries.items.len - drop_count;
    std.mem.copyForwards(Entry, self.entries.items[0..remaining], self.entries.items[drop_count..]);
    self.entries.items.len = remaining;
}

fn implRestoreMeta(self: *Outbox, b: *Budget, acked_seq: u64, next_seq: u64) void {
    if (next_seq > self.next_seq) self.next_seq = next_seq;
    self.ack(b, acked_seq);
}

fn implScan(self: *const Outbox, a: std.mem.Allocator, after_seq: u64, limit: usize, local_only: bool) !ScanPage {
    const start = firstAfter(self.entries.items, after_seq);
    const tail = self.entries.items[start..];
    const available = countMatching(tail, local_only);
    const count = @min(available, limit);
    const out = try a.alloc(Entry, count);
    var built: usize = 0;
    errdefer {
        for (out[0..built]) |item| freeEntry(a, item);
        a.free(out);
    }
    for (tail) |item| {
        if (built == count) break;
        if (local_only and item.origin_node_id != null) continue;
        out[built] = try cloneEntry(a, item);
        built += 1;
    }
    return .{
        .acked_seq = self.acked_seq,
        .next_seq = self.next_seq,
        .pending = self.entries.items.len,
        .has_more = available > count,
        .entries = out,
    };
}

fn countMatching(items: []const Entry, local_only: bool) usize {
    if (!local_only) return items.len;
    var count: usize = 0;
    for (items) |item| if (item.origin_node_id == null) {
        count += 1;
    };
    return count;
}

fn isOriginField(name: []const u8) bool {
    return std.mem.eql(u8, name, "origin_node_id") or std.mem.eql(u8, name, "origin_seq");
}

fn stringifyEntry(self: Entry, s: *std.json.Stringify) !void {
    try s.beginObject();
    inline for (@typeInfo(Entry).@"struct".fields) |field| {
        if (comptime !isOriginField(field.name)) {
            try s.objectField(field.name);
            try s.write(@field(self, field.name));
        }
    }
    if (self.origin_node_id) |node| {
        try s.objectField("origin_node_id");
        try s.write(node);
    }
    if (self.origin_seq) |seq| {
        try s.objectField("origin_seq");
        try s.write(seq);
    }
    try s.endObject();
}

fn firstAfter(items: []const Entry, after_seq: u64) usize {
    for (items, 0..) |item, idx| {
        if (item.outbox_seq > after_seq) return idx;
    }
    return items.len;
}

fn implFindByOperation(self: *const Outbox, operation_id: []const u8) ?Entry {
    var i = self.entries.items.len;
    while (i > 0) {
        i -= 1;
        if (std.mem.eql(u8, self.entries.items[i].operation_id, operation_id)) return self.entries.items[i];
    }
    return null;
}

pub fn cloneEntry(a: std.mem.Allocator, item: Entry) !Entry {
    const pool_id = try a.dupe(u8, item.pool_id);
    errdefer a.free(pool_id);
    const exp_id = try a.dupe(u8, item.experience_id);
    errdefer a.free(exp_id);
    const op_id = try a.dupe(u8, item.operation_id);
    errdefer a.free(op_id);
    const intent_hash = if (item.intent_hash) |hash| try a.dupe(u8, hash) else null;
    errdefer if (intent_hash) |hash| a.free(hash);
    const origin_node_id = if (item.origin_node_id) |node| try a.dupe(u8, node) else null;
    errdefer if (origin_node_id) |node| a.free(node);
    const sid = try a.dupe(u8, item.session.id);
    errdefer a.free(sid);
    const mems = try occ.cloneStrings(a, item.memory_ids);
    errdefer occ.freeStrings(a, mems);
    const prev = try occ.cloneStrings(a, item.previous);
    return .{
        .outbox_seq = item.outbox_seq,
        .pool_id = pool_id,
        .pool_incarnation = item.pool_incarnation,
        .experience_id = exp_id,
        .operation_id = op_id,
        .intent_hash = intent_hash,
        .origin_node_id = origin_node_id,
        .origin_seq = item.origin_seq,
        .session = .{ .kind = item.session.kind, .id = sid },
        .session_head = item.session_head,
        .occurred_at_us = item.occurred_at_us,
        .memory_ids = mems,
        .previous = prev,
    };
}

pub fn freeEntry(a: std.mem.Allocator, item: Entry) void {
    a.free(item.pool_id);
    a.free(item.experience_id);
    a.free(item.operation_id);
    if (item.intent_hash) |hash| a.free(hash);
    if (item.origin_node_id) |node| a.free(node);
    a.free(item.session.id);
    occ.freeStrings(a, item.memory_ids);
    occ.freeStrings(a, item.previous);
}
