//! Stored format 2 refusals: a corrupted compressed payload in the journal or in a checkpoint row
//! fails recovery as corrupt storage, and a store of stored format 1 (bare JSON bodies) is refused
//! as outdated. Every refused store is left exactly as it was.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");
const io = @import("../storage/io.zig");
const db = @import("../storage/lmdb.zig");
const files = @import("../storage/files.zig");
const content = ("the lantern by the gate swung slowly while the tired dog slept. " ** 20);
const values = [_]f32{ 0.5, -0.0, 2.0 };

const Change = enum { flip_compressed, bare_json };

fn seed(root: *const s.Root, checkpoint: bool) !void {
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    try s.callerPool(owner, values.len);
    try s.putVector(owner, "1", content, &values);
    if (!checkpoint) return;
    const published = try @import("../storage/checkpoint.zig").reconstruct(owner.journal, owner.root, .until_deadline, time.nanoTimestamp() + 5 * std.time.ns_per_s);
    published.deinit();
}

/// A stored body changed as `change` says: one compressed byte flipped, or written as stored format 1.
fn changed(a: std.mem.Allocator, stored: []const u8, change: Change) ![]u8 {
    const body = @import("../storage/body.zig");
    const parts = try body.split(stored);
    switch (change) {
        .bare_json => return a.dupe(u8, parts.json),
        .flip_compressed => {
            try t.expect(std.mem.indexOf(u8, parts.json, "\"encoding\":\"deflate\"") != null);
            const result = try a.dupe(u8, stored);
            result[stored.len - parts.attachment.len + 3] ^= 0x10;
            return result;
        },
    }
}

/// Rewrites every journal frame for which `pick` holds; each keeps a valid length and CRC-32.
fn rewriteJournal(layer: []const u8, change: Change) !void {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const journal = try s.readFile(layer, "journal.v2");
    defer t.allocator.free(journal);
    const all = try s.frames(journal);
    defer t.allocator.free(all);
    var out: std.ArrayList(u8) = .empty;
    try out.appendSlice(a, journal[0..24]);
    for (all) |item| {
        const stored = journal[item.start + 12 .. item.end];
        const pick = change == .bare_json or item.attachment.len != 0;
        try out.appendSlice(a, if (pick) try s.frame(a, try changed(a, stored, change)) else journal[item.start..item.end]);
    }
    try s.writeFile(layer, "journal.v2", out.items);
}

/// Rewrites one canonical row of the published checkpoint, then its manifest descriptor.
fn rewriteRow(layer: []const u8, key: []const u8, change: Change) !void {
    const dir = try io.Dir.open(layer);
    defer dir.close();
    const root = try files.loadRoot(t.allocator, dir);
    defer root.deinit();
    var body = root.value.body;
    var snapshot = body.snapshot.?;
    const path = try std.fmt.allocPrintSentinel(t.allocator, "{s}/{s}", .{ layer, snapshot.file.path }, 0);
    defer t.allocator.free(path);
    try editRow(path, key, change);
    var lock_name: [128]u8 = undefined;
    try @import("../storage/directory.zig").remove(dir, try std.fmt.bufPrint(&lock_name, "{s}-lock", .{snapshot.file.path}));
    snapshot.file = try files.descriptor(dir, snapshot.file.path);
    body.snapshot = snapshot;
    const next = try @import("../storage/manifest.zig").Root.make(t.allocator, body);
    defer next.deinit();
    try files.publish(t.allocator, dir, next);
}

fn editRow(path: [:0]const u8, key: []const u8, change: Change) !void {
    const env = try db.open(path, false);
    defer env.close();
    var tx = try db.Transaction.begin(&env, false);
    defer tx.abort();
    const old = (try tx.get(env.canonical, key)).?;
    const next = try changed(t.allocator, old, change);
    defer t.allocator.free(next);
    try tx.put(env.canonical, key, next, false);
    try tx.commit();
}

/// Opening the store fails with `expected` and changes none of its files.
fn expectRefused(root: *const s.Root, layer: []const u8, name: []const u8, expected: anyerror) !void {
    const before = try s.readFile(layer, name);
    defer t.allocator.free(before);
    try t.expectError(expected, Engine.open(t.allocator, root.path));
    const after = try s.readFile(layer, name);
    defer t.allocator.free(after);
    try t.expectEqualSlices(u8, before, after);
}

fn checkpointName(layer: []const u8, buffer: []u8) ![]const u8 {
    const dir = try io.Dir.open(layer);
    defer dir.close();
    const root = try files.loadRoot(t.allocator, dir);
    defer root.deinit();
    const name = root.value.body.snapshot.?.file.path;
    @memcpy(buffer[0..name.len], name);
    return buffer[0..name.len];
}

test "a flipped byte of compressed content in a committed journal frame fails recovery as corrupt" {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try seed(&root, false);
    try rewriteJournal(layer, .flip_compressed);
    try expectRefused(&root, layer, "journal.v2", error.CorruptStorage);
}

test "a flipped byte of compressed content in a checkpoint row fails recovery as corrupt" {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try seed(&root, true);
    var key: [16]u8 = undefined;
    try rewriteRow(layer, try @import("effect.zig").memoryKey(&key, "a", 1), .flip_compressed);
    var name: [80]u8 = undefined;
    try expectRefused(&root, layer, try checkpointName(layer, &name), error.CorruptStorage);
}

test "a journal of stored format 1 (bare JSON frames) is refused as outdated and left untouched" {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try seed(&root, false);
    try rewriteJournal(layer, .bare_json);
    try expectRefused(&root, layer, "journal.v2", error.OutdatedStoreFormat);
}

test "a checkpoint row of stored format 1 (bare JSON) is refused as outdated and left untouched" {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    try seed(&root, true);
    try rewriteRow(layer, "\x00a", .bare_json);
    var name: [80]u8 = undefined;
    try expectRefused(&root, layer, try checkpointName(layer, &name), error.OutdatedStoreFormat);
}
