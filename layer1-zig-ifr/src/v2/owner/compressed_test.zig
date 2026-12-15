//! Layer 1 stores content compressed and embeddings as little-endian f32, in the journal and in
//! the checkpoint, and every acknowledged put comes back whole after any cut of the journal.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");
const dimensions = 6;
const sentence = "the lantern by the gate swung slowly while the tired dog slept";
const said_sixty_times = (sentence ++ ". ") ** 60;
const mixed = [_][]const u8{ (sentence ++ ", ") ** 8, "a short note about the weather by the river, kept for later", "zq9#Xv!0pL" };
const ids = [_][]const u8{ "1", "2", "3", "4" };

fn deadline() i128 {
    return time.nanoTimestamp() + 5 * std.time.ns_per_s;
}

fn vector(seed: usize) [dimensions]f32 {
    const value: f32 = @floatFromInt(seed + 1);
    return .{ value * 0.25, -0.0, 1.401298464324817e-45, -3.0e-39, 1.0 / (value + 2.0), -2.5 };
}

test "a sentence said sixty times is not kept in plain bytes by the journal or the checkpoint" {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    const owner = try Engine.open(t.allocator, root.path);
    try s.callerPool(owner, dimensions);
    try s.putVector(owner, "1", said_sixty_times, &vector(0));
    try t.expectEqual(0, try s.occurrences(layer, sentence));
    try t.expect(try s.occurrences(layer, std.mem.sliceAsBytes(&vector(0))) >= 1);
    try t.expect(try storedBytes(layer) < said_sixty_times.len / 10);
    const checkpoint = try @import("../storage/checkpoint.zig").reconstruct(owner.journal, owner.root, .until_deadline, deadline());
    checkpoint.deinit();
    try t.expectEqual(0, try s.occurrences(layer, sentence));
    try t.expect(try s.occurrences(layer, std.mem.sliceAsBytes(&vector(0))) >= 1);
    const before = (try s.recordBytes(owner.registry, 1)).?;
    defer t.allocator.free(before);
    s.stop(owner);
    const reopened = try Engine.open(t.allocator, root.path);
    defer s.stop(reopened);
    const after = (try s.recordBytes(reopened.registry, 1)).?;
    defer t.allocator.free(after);
    try t.expectEqualSlices(u8, before, after);
    const held = (try s.get(reopened.registry, "a", 1, deadline())).?;
    defer held.deinit();
    try t.expectEqualStrings(said_sixty_times, held.content());
}

/// The bytes the journal keeps for the one stored put: its attachment, content then embedding.
fn storedBytes(layer: []const u8) !usize {
    const journal = try s.readFile(layer, "journal.v2");
    defer t.allocator.free(journal);
    const all = try s.frames(journal);
    defer t.allocator.free(all);
    var total: usize = 0;
    for (all) |item| total += item.attachment.len;
    try t.expect(total > dimensions * 4);
    return total;
}

/// The end offset of every commit marker in a journal.
fn commitEnds(journal: []const u8) ![]usize {
    const all = try s.frames(journal);
    defer t.allocator.free(all);
    var ends: std.ArrayList(usize) = .empty;
    errdefer ends.deinit(t.allocator);
    for (all) |item| {
        if (std.mem.indexOf(u8, item.json, "\"kind\":\"commit\"") != null) try ends.append(t.allocator, item.end);
    }
    return ends.toOwnedSlice(t.allocator);
}

/// Recovery of `layer` holds the pool once one group is committed and then exactly the puts
/// of the later committed groups, each byte for byte as it was acknowledged.
fn expectRecovered(layer: []const u8, committed_groups: usize, before: []const []const u8) !void {
    const recovered = try @import("recovery.zig").open(t.allocator, layer);
    defer {
        @import("../storage/journal.zig").destroy(recovered.journal);
        recovered.registry.deinit();
    }
    const stats = try recovered.registry.stats(deadline());
    try t.expectEqual(@min(committed_groups, 1), stats.pools);
    if (committed_groups == 0) return;
    try t.expectEqual(committed_groups - 1, stats.records);
    for (before, 1..) |bytes, memory_id| {
        const now = try s.recordBytes(recovered.registry, memory_id);
        defer if (now) |held| t.allocator.free(held);
        if (memory_id < committed_groups) try t.expectEqualSlices(u8, bytes, now.?) else try t.expect(now == null);
    }
}

test "every cut of the journal reopens with exactly the puts committed before it, byte for byte" {
    var root = try s.Root.create();
    defer root.deinit();
    const layer = try s.layerPath(&root);
    defer t.allocator.free(layer);
    var before: [mixed.len][]u8 = undefined;
    const owner = try Engine.open(t.allocator, root.path);
    try s.callerPool(owner, dimensions);
    for (mixed, 0..) |content, index| try s.putVector(owner, ids[index], content, &vector(index));
    for (&before, 1..) |*slot, memory_id| slot.* = (try s.recordBytes(owner.registry, memory_id)).?;
    defer for (before) |bytes| t.allocator.free(bytes);
    s.stop(owner);
    const journal = try s.readFile(layer, "journal.v2");
    defer t.allocator.free(journal);
    const ends = try commitEnds(journal);
    defer t.allocator.free(ends);
    try t.expectEqual(mixed.len + 1, ends.len);
    for (24..journal.len + 1) |cut| {
        try s.writeFile(layer, "journal.v2", journal[0..cut]);
        var groups: usize = 0;
        for (ends) |end| groups += @intFromBool(end <= cut);
        try expectRecovered(layer, groups, &before);
    }
}

const Answer = struct { ids: [4]u64 = @splat(0), scores: [4]u64 = @splat(0) };

fn answer(owner: *Engine, query: []const f32) !Answer {
    const found = try owner.registry.nearest("a", .{ .embedding = .{ .space_id = "caller", .values = query }, .limit = 4, .minimum_score = -1 }, deadline());
    try t.expectEqual(4, found.count);
    var result: Answer = .{};
    for (found.hits[0..found.count], 0..) |hit, index| {
        result.ids[index] = hit.memory_id;
        result.scores[index] = @bitCast(hit.score);
    }
    return result;
}

test "checkpoint rows and the journal tail give back every record and nearest scores bit for bit" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    try s.callerPool(owner, dimensions);
    for (mixed, 0..) |content, index| try s.putVector(owner, ids[index], content, &vector(index));
    const checkpoint = try @import("../storage/checkpoint.zig").reconstruct(owner.journal, owner.root, .until_deadline, deadline());
    checkpoint.deinit();
    try s.putVector(owner, "4", said_sixty_times, &vector(3));
    var before: [4][]u8 = undefined;
    for (&before, 1..) |*slot, memory_id| slot.* = (try s.recordBytes(owner.registry, memory_id)).?;
    defer for (before) |bytes| t.allocator.free(bytes);
    const queries = [_][dimensions]f32{ vector(7), .{ 1, 2, -3, 0.5, -0.25, 9 } };
    var answers: [queries.len]Answer = undefined;
    for (queries, &answers) |query, *slot| slot.* = try answer(owner, &query);
    s.stop(owner);
    const reopened = try Engine.open(t.allocator, root.path);
    defer s.stop(reopened);
    for (before, 1..) |bytes, memory_id| {
        const after = (try s.recordBytes(reopened.registry, memory_id)).?;
        defer t.allocator.free(after);
        try t.expectEqualSlices(u8, bytes, after);
    }
    for (queries, answers) |query, expected| try t.expectEqual(expected, try answer(reopened, &query));
}
