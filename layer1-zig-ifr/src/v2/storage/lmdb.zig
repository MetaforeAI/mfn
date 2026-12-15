//! Real LMDB immutable checkpoint I/O; never a live canonical database.
const std = @import("std");
const io = @import("io.zig");
pub const c = @cImport({
    @cInclude("lmdb.h");
});
pub const Env = struct {
    ptr: *c.MDB_env,
    canonical: c.MDB_dbi,
    receipts: c.MDB_dbi,
    metadata: c.MDB_dbi,
    pub const close = closeEnv;
};
pub const Transaction = struct {
    ptr: ?*c.MDB_txn,
    env: *const Env,
    pub const begin = implBegin;
    pub const abort = implAbort;
    pub const commit = implCommit;
    pub const put = implPut;
    pub const get = implGet;
    pub const delete = implDelete;
    pub const rows = implRows;
};

pub fn check(code: c_int) !void {
    if (code == 0) return;
    return switch (code) {
        c.MDB_MAP_FULL, c.MDB_TXN_FULL, c.MDB_DBS_FULL => error.Capacity,
        c.MDB_CORRUPTED, c.MDB_INVALID, c.MDB_PAGE_NOTFOUND, c.MDB_VERSION_MISMATCH => error.CorruptStorage,
        c.MDB_KEYEXIST => error.Conflict,
        else => error.StorageIo,
    };
}

pub fn open(path: [:0]const u8, readonly: bool) !Env {
    var pointer: ?*c.MDB_env = null;
    try check(c.mdb_env_create(&pointer));
    const env = pointer.?;
    errdefer c.mdb_env_close(env);
    try check(c.mdb_env_set_maxdbs(env, 3));
    if (!readonly) try check(c.mdb_env_set_mapsize(env, @as(usize, 4) * 1024 * 1024 * 1024));
    const flags: c_uint = @intCast(c.MDB_NOSUBDIR | (if (readonly) c.MDB_RDONLY | c.MDB_NOLOCK else @as(c_int, 0)));
    try check(c.mdb_env_open(env, path.ptr, flags, 0o600));
    var tx: ?*c.MDB_txn = null;
    try check(c.mdb_txn_begin(env, null, if (readonly) c.MDB_RDONLY else 0, &tx));
    errdefer c.mdb_txn_abort(tx);
    const db_flags: c_uint = if (readonly) 0 else c.MDB_CREATE;
    var result: Env = .{ .ptr = env, .canonical = 0, .receipts = 0, .metadata = 0 };
    try check(c.mdb_dbi_open(tx, "canonical", db_flags, &result.canonical));
    try check(c.mdb_dbi_open(tx, "receipts", db_flags, &result.receipts));
    try check(c.mdb_dbi_open(tx, "metadata", db_flags, &result.metadata));
    const commit_result = c.mdb_txn_commit(tx);
    tx = null;
    try check(commit_result);
    return result;
}

fn closeEnv(self: Env) void {
    c.mdb_env_close(self.ptr);
}

fn implBegin(env: *const Env, readonly: bool) !Transaction {
    var tx: ?*c.MDB_txn = null;
    try check(c.mdb_txn_begin(env.ptr, null, if (readonly) c.MDB_RDONLY else 0, &tx));
    return .{ .ptr = tx, .env = env };
}

fn implAbort(self: *Transaction) void {
    if (self.ptr) |tx| c.mdb_txn_abort(tx);
    self.ptr = null;
}

fn implCommit(self: *Transaction) !void {
    const tx = self.ptr orelse return error.Closed;
    self.ptr = null;
    try check(c.mdb_txn_commit(tx));
}

fn item(bytes: []const u8) c.MDB_val {
    return .{ .mv_size = bytes.len, .mv_data = @constCast(bytes.ptr) };
}

fn implPut(self: *Transaction, db: c.MDB_dbi, key: []const u8, value: []const u8, exclusive: bool) !void {
    if (key.len == 0 or key.len > 511 or value.len > @import("body.zig").max_bytes) return error.Capacity;
    var k = item(key);
    var v = item(value);
    try check(c.mdb_put(self.ptr, db, &k, &v, if (exclusive) c.MDB_NOOVERWRITE else 0));
}

fn implGet(self: *Transaction, db: c.MDB_dbi, key: []const u8) !?[]const u8 {
    var k = item(key);
    var value: c.MDB_val = undefined;
    const result = c.mdb_get(self.ptr, db, &k, &value);
    if (result == c.MDB_NOTFOUND) return null;
    try check(result);
    return @as([*]const u8, @ptrCast(value.mv_data))[0..value.mv_size];
}

fn implDelete(self: *Transaction, db: c.MDB_dbi, key: []const u8) !void {
    var k = item(key);
    const result = c.mdb_del(self.ptr, db, &k, null);
    if (result != c.MDB_NOTFOUND) try check(result);
}

fn implRows(self: *Transaction, db: c.MDB_dbi, consumer: anytype) !void {
    var cursor: ?*c.MDB_cursor = null;
    try check(c.mdb_cursor_open(self.ptr, db, &cursor));
    defer c.mdb_cursor_close(cursor);
    var key: c.MDB_val = undefined;
    var value: c.MDB_val = undefined;
    var next = c.mdb_cursor_get(cursor, &key, &value, c.MDB_FIRST);
    while (next != c.MDB_NOTFOUND) {
        try check(next);
        if (key.mv_size == 0 or key.mv_size > 511 or value.mv_size > @import("body.zig").max_bytes) return error.CorruptStorage;
        try consumer.row(@as([*]const u8, @ptrCast(key.mv_data))[0..key.mv_size], @as([*]const u8, @ptrCast(value.mv_data))[0..value.mv_size]);
        next = c.mdb_cursor_get(cursor, &key, &value, c.MDB_NEXT);
    }
}

pub fn deletePrefix(tx: *Transaction, prefix: []const u8) !bool {
    var cursor: ?*c.MDB_cursor = null;
    try check(c.mdb_cursor_open(tx.ptr, tx.env.canonical, &cursor));
    defer c.mdb_cursor_close(cursor);
    for (0..128) |_| {
        var key = item(prefix);
        var value: c.MDB_val = undefined;
        const found = c.mdb_cursor_get(cursor, &key, &value, c.MDB_SET_RANGE);
        if (found == c.MDB_NOTFOUND) return false;
        try check(found);
        if (!std.mem.startsWith(u8, @as([*]const u8, @ptrCast(key.mv_data))[0..key.mv_size], prefix)) return false;
        try check(c.mdb_cursor_del(cursor, 0));
    }
    return true;
}

pub fn deleteRange(tx: *Transaction, prefix: []const u8, inclusive_end: []const u8) !bool {
    var cursor: ?*c.MDB_cursor = null;
    try check(c.mdb_cursor_open(tx.ptr, tx.env.canonical, &cursor));
    defer c.mdb_cursor_close(cursor);
    for (0..128) |_| {
        var key = item(prefix);
        var value: c.MDB_val = undefined;
        const found = c.mdb_cursor_get(cursor, &key, &value, c.MDB_SET_RANGE);
        if (found == c.MDB_NOTFOUND) return false;
        try check(found);
        const current = @as([*]const u8, @ptrCast(key.mv_data))[0..key.mv_size];
        if (!std.mem.startsWith(u8, current, prefix) or std.mem.order(u8, current, inclusive_end) == .gt) return false;
        try check(c.mdb_cursor_del(cursor, 0));
    }
    return true;
}
