//! What a killed layer 1 leaves: an unpublished checkpoint candidate and its LMDB lock
//! file, a new segment or pin journal never published, a temporary of an atomic write.
//! At open, before the writer starts, a file is removed only when its name is one layer 1
//! creates (a fixed prefix, a UUID, a fixed suffix), neither the manifest nor any lease
//! names it, and it is a plain file (regular, private, one link). Every other entry is left
//! as it is, never followed or opened.
const std = @import("std");
const io = @import("io.zig");
const m = @import("manifest.zig");
const pins = @import("pins.zig");
const directory = @import("directory.zig");
pub const Pattern = struct { prefix: []const u8, suffix: []const u8 };
const created = [_]Pattern{
    .{ .prefix = "checkpoint-", .suffix = ".mdb" },
    .{ .prefix = "checkpoint-", .suffix = ".mdb-lock" },
    .{ .prefix = "wal-", .suffix = ".v2" },
    .{ .prefix = "pin-wal-", .suffix = ".v2" },
    .{ .prefix = "pending-", .suffix = "" },
};

/// True when `name` is `<prefix><uuid><suffix>` for one of `patterns`.
pub fn ours(name: []const u8, patterns: []const Pattern) bool {
    for (patterns) |pattern| {
        if (name.len != pattern.prefix.len + 36 + pattern.suffix.len) continue;
        if (!std.mem.startsWith(u8, name, pattern.prefix) or !std.mem.endsWith(u8, name, pattern.suffix)) continue;
        _ = @import("uuid.zig").parse(name[pattern.prefix.len..][0..36], false) catch continue;
        return true;
    }
    return false;
}

pub const temporary = [_]Pattern{.{ .prefix = "pending-", .suffix = "" }};

/// Removes the unnamed files layer 1 created in its directory and in `pins/`.
pub fn reclaim(a: std.mem.Allocator, dir: io.Dir, body: m.Body) !void {
    const lease_dir = try dir.child("pins");
    defer lease_dir.close();
    var leases = try pins.list(a, lease_dir);
    defer leases.deinit(a);
    defer for (leases.items) |lease| lease.deinit();
    try sweep(a, dir, &created, body, leases.items);
    try sweep(a, lease_dir, &temporary, null, &.{});
}

fn sweep(a: std.mem.Allocator, dir: io.Dir, patterns: []const Pattern, body: ?m.Body, leases: []const pins.Owned) !void {
    const names = directory.names(a, dir, 8192) catch |err| {
        if (err == error.Capacity) return; // Housekeeping never refuses an open; the files stay.
        return err;
    };
    defer a.free(names);
    defer directory.freeNames(a, names);
    for (names) |name| {
        if (!ours(name, patterns)) continue;
        if (body) |named| if (listed(named, name) or pins.protected(leases, name)) continue;
        if (!try dir.plain(name)) continue; // A symlink, directory, hard link or FIFO: not layer 1's.
        directory.remove(dir, name) catch |err| {
            if (err == error.UnsafePermissions or err == error.UnsafePath) continue; // Not a file layer 1 wrote.
            return err;
        };
    }
}

/// Every file the manifest names: active, sealed, checkpoint and retired.
fn listed(body: m.Body, name: []const u8) bool {
    if (std.mem.eql(u8, body.active_path, name)) return true;
    if (body.snapshot) |snapshot| if (std.mem.eql(u8, snapshot.file.path, name)) return true;
    for (body.sealed_segments) |segment| if (std.mem.eql(u8, segment.file.path, name)) return true;
    for (body.retired_files) |file| if (std.mem.eql(u8, file.path, name)) return true;
    return false;
}
