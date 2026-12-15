//! What open reclaims: only files layer 1 itself creates that nothing names, and an
//! interrupted first start. Every other file is kept, and an unknown one still refuses a first start.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const io = @import("../storage/io.zig");
const time = @import("../../platform/time.zig");
const stray_id = "30000000-abcd-4000-8000-00000000000";
/// A journal header as the first start writes it: magic, then a store generation.
const header = "MFNWAL2\n".* ++ [_]u8{7} ** 16;

fn create(dir: io.Dir, name: []const u8, bytes: []const u8) !void {
    const fd = try dir.file(name, true);
    defer _ = io.c.close(fd);
    try io.writeAll(fd, bytes);
}

/// Whether `name` exists in `layer`, or under its `pins/` when it begins `pins/`.
fn exists(layer: []const u8, name: []const u8) !bool {
    const dir = try io.Dir.open(layer);
    defer dir.close();
    if (!std.mem.startsWith(u8, name, "pins/")) return dir.exists(name);
    const pins = try dir.child("pins");
    defer pins.close();
    return pins.exists(name[5..]);
}

/// Every kind of file a killed layer 1 leaves, each with a name it creates and nothing names.
const strays = [_][]const u8{
    "checkpoint-" ++ stray_id ++ "1.mdb",
    "checkpoint-" ++ stray_id ++ "1.mdb-lock",
    "wal-" ++ stray_id ++ "2.v2",
    "pin-wal-" ++ stray_id ++ "3.v2",
    "pending-" ++ stray_id ++ "4",
    "pins/pending-" ++ stray_id ++ "5",
};
/// Names layer 1 never creates; they are never removed.
const foreign = [_][]const u8{ "notes.txt", "checkpoint-x.mdb", "wal-" ++ stray_id ++ "6.v2.bak", "pending-" ++ stray_id ++ "7.json", "pins/pending-notes" };

/// A closed store holding memory 1, a checkpoint and a lease.
fn populated(root: *const s.Root) !void {
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    try s.fixture(owner, "kept", .{});
    const checkpoint = try @import("../storage/checkpoint.zig").reconstruct(owner.journal, owner.root, .until_deadline, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    checkpoint.deinit();
    const lease = try @import("../storage/pins.zig").pin(owner.journal, "20000000-abcd-4000-8000-000000000002", time.nanoTimestamp() + 5 * std.time.ns_per_s);
    lease.deinit();
}

test "open reclaims unnamed files layer 1 creates and keeps every named or unknown file" {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try populated(&root);
    const dir = try io.Dir.open(layer);
    defer dir.close();
    const pins = try dir.child("pins");
    defer pins.close();
    for (strays ++ foreign) |name| {
        if (std.mem.startsWith(u8, name, "pins/")) try create(pins, name[5..], "x") else try create(dir, name, "x");
    }
    const before = try @import("../storage/files.zig").loadRoot(t.allocator, dir);
    defer before.deinit();
    const reopened = try Engine.open(t.allocator, root.path);
    defer s.stop(reopened);
    for (strays) |name| try t.expect(!try exists(layer, name));
    for (foreign) |name| try t.expect(try exists(layer, name));
    const body = before.value.body;
    try t.expect(try exists(layer, body.active_path));
    try t.expect(try exists(layer, body.snapshot.?.file.path));
    for (body.sealed_segments) |segment| try t.expect(try exists(layer, segment.file.path));
    try t.expect(try exists(layer, "pins/20000000-abcd-4000-8000-000000000002.json"));
    const held = try s.get(reopened.registry, "a", 1, time.nanoTimestamp() + std.time.ns_per_s);
    try t.expect(held != null);
    held.?.deinit();
}

fn firstStart(root: *s.Root, files: []const [2][]const u8) ![]u8 {
    const layer = try s.layerPath(root);
    errdefer t.allocator.free(layer);
    const dir = try io.Dir.open(layer);
    defer dir.close();
    for (files) |file| try create(dir, file[0], file[1]);
    return layer;
}

test "a first start killed after the journal header opens as an empty store" {
    const states = [_][]const [2][]const u8{
        &.{ .{ "intent.v2", "MFN-CI2\n" }, .{ "journal.v2", &header } },
        &.{ .{ "intent.v2", "MFN-CI2\n" }, .{ "journal.v2", header[0..11] }, .{ "pending-" ++ stray_id ++ "8", "{" } },
        &.{ .{ "intent.v2", "MFN-" }, .{ "journal.v2", "" } },
        &.{.{ "intent.v2", "" }},
    };
    for (states) |files| {
        var root = try s.Root.create();
        defer root.deinit();
        const layer = try firstStart(&root, files);
        defer t.allocator.free(layer);
        const owner = try Engine.open(t.allocator, root.path);
        defer s.stop(owner);
        try t.expectEqual(0, (try owner.registry.stats(time.nanoTimestamp() + std.time.ns_per_s)).records);
        try t.expect(!try exists(layer, "pending-" ++ stray_id ++ "8"));
        try s.fixture(owner, "first", .{});
    }
}

test "a directory with no manifest that holds anything written or unknown is refused and untouched" {
    const states = [_][]const [2][]const u8{
        &.{ .{ "intent.v2", "MFN-CI2\n" }, .{ "journal.v2", &(header ++ "x".*) } },
        &.{ .{ "intent.v2", "MFN-CI2\n" }, .{ "journal.v2", "NOTAWAL!" } },
        &.{ .{ "intent.v2", "MFN-CI2\n" }, .{ "notes.txt", "x" } },
        &.{.{ "intent.v2", "MFN-CI1\n" }},
    };
    for (states) |files| {
        var root = try s.Root.create();
        defer root.deinit();
        const layer = try firstStart(&root, files);
        defer t.allocator.free(layer);
        try t.expectError(error.UnsupportedStorage, Engine.open(t.allocator, root.path));
        for (files) |file| {
            const bytes = try s.readFile(layer, file[0]);
            defer t.allocator.free(bytes);
            try t.expectEqualStrings(file[1], bytes);
        }
        try t.expect(!try exists(layer, "manifest.v2.json"));
    }
}

/// Entries that are not a plain file layer 1 wrote: a symlink, a directory, a second link to
/// a file, a FIFO, and a regular file others may read.
const Kind = enum { symlink, directory, hardlink, fifo, shared };
/// The forms open reclaims, as prefix and suffix around a UUID.
const forms = [_][2][]const u8{ .{ "checkpoint-", ".mdb" }, .{ "checkpoint-", ".mdb-lock" }, .{ "wal-", ".v2" }, .{ "pin-wal-", ".v2" }, .{ "pending-", "" }, .{ "pins/pending-", "" } };
const left_id = "40000000-abcd-4000-8000-000000000001";
const plain_id = "40000000-abcd-4000-8000-000000000002";

fn formName(buffer: []u8, form: [2][]const u8, uuid_text: []const u8) ![]const u8 {
    return std.fmt.bufPrint(buffer, "{s}{s}{s}", .{ form[0], uuid_text, form[1] });
}

const Place = struct { dir: io.Dir, name: []const u8 };

/// The directory `name` lives in (`layer`, or its `pins/`) and its name there; caller closes.
fn place(layer: []const u8, name: []const u8) !Place {
    const dir = try io.Dir.open(layer);
    if (!std.mem.startsWith(u8, name, "pins/")) return .{ .dir = dir, .name = name };
    defer dir.close();
    return .{ .dir = try dir.child("pins"), .name = name[5..] };
}

/// What a stray entry points at: the store's manifest (symlinks) and a file outside it (hard links).
const Targets = struct { manifest: [4096:0]u8 = undefined, other: [4096:0]u8 = undefined };

fn targets(root: *const s.Root, layer: []const u8) !Targets {
    var result: Targets = .{};
    _ = try std.fmt.bufPrintZ(&result.manifest, "{s}/manifest.v2.json", .{layer});
    _ = try std.fmt.bufPrintZ(&result.other, "{s}/other", .{root.path});
    const dir = try io.Dir.open(root.path);
    defer dir.close();
    try create(dir, "other", "x");
    return result;
}

fn made(result: c_int) !void {
    if (result != 0) return io.failure();
}

/// Makes `name` an entry of `kind`: a symlink to the manifest, a directory holding a file, a
/// second link to a file outside the store, a FIFO, or a file of mode 0644.
fn plant(layer: []const u8, name: []const u8, kind: Kind, to: *const Targets) !void {
    const at = try place(layer, name);
    defer at.dir.close();
    var buffer: [129]u8 = undefined;
    const path = try io.nameZ(&buffer, at.name);
    switch (kind) {
        .symlink => try made(io.c.symlinkat(&to.manifest, at.dir.fd, path.ptr)),
        .hardlink => try made(io.c.linkat(io.c.AT_FDCWD, &to.other, at.dir.fd, path.ptr, 0)),
        .fifo => try made(io.c.mkfifoat(at.dir.fd, path.ptr, 0o600)),
        .shared => {
            try create(at.dir, at.name, "x");
            try made(io.c.fchmodat(at.dir.fd, path.ptr, 0o644, 0));
        },
        .directory => {
            try made(io.c.mkdirat(at.dir.fd, path.ptr, 0o700));
            const inside = try at.dir.child(at.name);
            defer inside.close();
            try create(inside, "inside", "kept");
        },
    }
}

/// An entry as seen without following it, and whether a directory still holds its file.
const Seen = struct { mode: u32, inode: u64, links: u64, size: i64, inside: bool };

fn seen(layer: []const u8, name: []const u8) !?Seen {
    const at = try place(layer, name);
    defer at.dir.close();
    var buffer: [129]u8 = undefined;
    const path = try io.nameZ(&buffer, at.name);
    var info: io.c.struct_stat = undefined;
    if (io.c.fstatat(at.dir.fd, path.ptr, &info, io.c.AT_SYMLINK_NOFOLLOW) != 0) {
        if (io.c.__errno_location().* == io.c.ENOENT) return null;
        return io.failure();
    }
    const directory = info.st_mode & io.c.S_IFMT == io.c.S_IFDIR;
    const inside = directory and io.c.faccessat(at.dir.fd, (try std.fmt.bufPrintZ(&buffer, "{s}/inside", .{at.name})).ptr, io.c.F_OK, io.c.AT_SYMLINK_NOFOLLOW) == 0;
    return .{ .mode = info.st_mode, .inode = info.st_ino, .links = info.st_nlink, .size = info.st_size, .inside = inside };
}

/// Plants an entry of `kind` under every reclaimable form and a plain orphan of each form
/// beside it, then records each entry (the hard links share one file, so after the last).
fn plantAll(layer: []const u8, kind: Kind, to: *const Targets, before: *[forms.len]Seen) !void {
    var buffer: [96]u8 = undefined;
    for (forms) |form| {
        try plant(layer, try formName(&buffer, form, left_id), kind, to);
        const orphan = try place(layer, try formName(&buffer, form, plain_id));
        defer orphan.dir.close();
        try create(orphan.dir, orphan.name, "x");
    }
    for (forms, 0..) |form, index| before[index] = (try seen(layer, try formName(&buffer, form, left_id))).?;
}

fn strayIsLeftAtOpen(kind: Kind) !void {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try populated(&root);
    const to = try targets(&root, layer);
    var before: [forms.len]Seen = undefined;
    try plantAll(layer, kind, &to, &before);
    const reopened = Engine.open(t.allocator, root.path) catch |err| {
        std.debug.print("a {s} of an own name refused the open: {s}\n", .{ @tagName(kind), @errorName(err) });
        return err;
    };
    defer s.stop(reopened);
    for (forms, 0..) |form, index| {
        var buffer: [96]u8 = undefined;
        try t.expect(!try exists(layer, try formName(&buffer, form, plain_id)));
        try t.expectEqualDeep(before[index], (try seen(layer, try formName(&buffer, form, left_id))).?);
    }
    const held = try s.get(reopened.registry, "a", 1, time.nanoTimestamp() + std.time.ns_per_s);
    try t.expect(held != null);
    held.?.deinit();
}

test "an entry of an own reclaimable name that is not a plain file is left as it is and the open goes on" {
    for (std.enums.values(Kind)) |kind| try strayIsLeftAtOpen(kind);
}

test "a first start killed beside a temporary name that is not a plain file opens empty and leaves it" {
    for (std.enums.values(Kind)) |kind| {
        var root = try s.Root.create();
        defer root.deinit();
        const layer = try firstStart(&root, &.{.{ "intent.v2", "MFN-CI2\n" }});
        defer t.allocator.free(layer);
        const to = try targets(&root, layer);
        const name = "pending-" ++ left_id;
        try plant(layer, name, kind, &to);
        const before = (try seen(layer, name)).?;
        const owner = Engine.open(t.allocator, root.path) catch |err| {
            std.debug.print("a {s} named like a temporary refused the first start: {s}\n", .{ @tagName(kind), @errorName(err) });
            return err;
        };
        defer s.stop(owner);
        try t.expectEqual(0, (try owner.registry.stats(time.nanoTimestamp() + std.time.ns_per_s)).records);
        try t.expectEqualDeep(before, (try seen(layer, name)).?);
    }
}
