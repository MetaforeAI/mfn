const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const json = @import("../protocol/json.zig");
const Registry = @import("state.zig").Registry;
const model = @import("../record.zig");
const resolver = @import("resolve.zig");

test "caller vectors are preserved and missing or foreign vectors are refused" {
    const registry = try Registry.create(t.allocator, 1024 * 1024);
    defer registry.deinit();
    try s.createPool(registry, "p", 10);
    const source = try s.canonical(t.allocator, 1, "source", 1);
    defer t.allocator.free(source);
    const parsed = try json.parse(t.allocator, source);
    defer parsed.deinit();
    const record = try json.typed(model.Canonical, parsed.arena.allocator(), parsed.value);
    const descriptor = @import("../protocol/payload.zig").Descriptor{ .vector_space = s.space, .capacity = 10 };
    var input = @import("../protocol/payload.zig").Put{ .memory_id = "9007199254740993", .content = "Hello HELLO 🧠" };
    try t.expectError(error.MissingVector, resolver.withPrevious(t.allocator, input, descriptor, record.provenance.receipt, 456, null));
    input.embedding = .{ .space_id = "other", .values = &.{ 1, 0 } };
    try t.expectError(error.InvalidVector, resolver.withPrevious(t.allocator, input, descriptor, record.provenance.receipt, 456, null));
    input.embedding = .{ .space_id = s.space.id, .values = &.{ 1, 0 } };
    const body = try resolver.withPrevious(t.allocator, input, descriptor, record.provenance.receipt, 456, null);
    defer t.allocator.free(body);
    var tx = try registry.begin(s.deadline());
    try tx.preparePut("p", body);
    tx.apply();
    tx.deinit();
    const view = (try s.get(registry, "p", 9007199254740993, s.deadline())).?;
    defer view.deinit();
    try t.expectEqualStrings(input.content, view.content());
    try t.expectEqualSlices(f32, input.embedding.?.values, view.snapshot().memory.embedding.values);
    try t.expectEqual(@as(u64, 456), view.snapshot().created_at_us);
    try t.expectEqual(@as(u64, 456), view.snapshot().occurred_at_us);
    try t.expect(view.snapshot().session == null);
    try t.expect(std.mem.indexOf(u8, body, "\"session\"") == null);
}

test "withOccurred keeps historical occurred_at_us distinct from created_at_us and preserves both on repeat" {
    const source = try s.canonical(t.allocator, 1, "source", 1);
    defer t.allocator.free(source);
    const parsed = try json.parse(t.allocator, source);
    defer parsed.deinit();
    const seed = try json.typed(model.Canonical, parsed.arena.allocator(), parsed.value);
    const descriptor = @import("../protocol/payload.zig").Descriptor{ .vector_space = s.space, .capacity = 10 };
    const input = @import("../protocol/payload.zig").Put{
        .memory_id = "77",
        .content = "historical event",
        .embedding = .{ .space_id = s.space.id, .values = &.{ 1, 0 } },
    };
    const historical: u64 = 1_680_000_000_000_000;
    const admitted: u64 = 1_792_200_000_000_000;
    const first_bytes = try resolver.withOccurred(t.allocator, input, descriptor, seed.provenance.receipt, admitted, historical, null);
    defer t.allocator.free(first_bytes);
    const first_tree = try json.parse(t.allocator, first_bytes);
    defer first_tree.deinit();
    const first = try json.typed(model.Canonical, first_tree.arena.allocator(), first_tree.value);
    try t.expectEqual(admitted, first.created_at_us);
    try t.expectEqual(historical, first.occurred_at_us);
    const repeat_bytes = try resolver.withOccurred(t.allocator, input, descriptor, seed.provenance.receipt, admitted + 500, historical + 999, first);
    defer t.allocator.free(repeat_bytes);
    const repeat_tree = try json.parse(t.allocator, repeat_bytes);
    defer repeat_tree.deinit();
    const repeat = try json.typed(model.Canonical, repeat_tree.arena.allocator(), repeat_tree.value);
    try t.expectEqual(admitted, repeat.created_at_us);
    try t.expectEqual(historical, repeat.occurred_at_us);
}

test "withExperience populates session, omits when null, and preserves origin session on repeat" {
    const p = @import("../protocol/payload.zig");
    const source = try s.canonical(t.allocator, 1, "source", 1);
    defer t.allocator.free(source);
    const parsed = try json.parse(t.allocator, source);
    defer parsed.deinit();
    const seed = try json.typed(model.Canonical, parsed.arena.allocator(), parsed.value);
    const descriptor: p.Descriptor = .{ .vector_space = s.space, .capacity = 10 };
    const input: p.Put = .{
        .memory_id = "88",
        .content = "session event",
        .embedding = .{ .space_id = s.space.id, .values = &.{ 1, 0 } },
    };
    const s1: p.Session = .{ .kind = .chat, .id = "s1" };
    const s2: p.Session = .{ .kind = .scene, .id = "s2" };
    const first_bytes = try resolver.withExperience(t.allocator, input, descriptor, seed.provenance.receipt, 900, 800, s1, null);
    defer t.allocator.free(first_bytes);
    try t.expect(std.mem.indexOf(u8, first_bytes, "\"session\":{\"kind\":\"chat\",\"id\":\"s1\"}") != null);
    const first_tree = try json.parse(t.allocator, first_bytes);
    defer first_tree.deinit();
    const first = try json.typed(model.Canonical, first_tree.arena.allocator(), first_tree.value);
    try t.expectEqual(.chat, first.session.?.kind);
    try t.expectEqualStrings("s1", first.session.?.id);
    const repeat_bytes = try resolver.withExperience(t.allocator, input, descriptor, seed.provenance.receipt, 950, 850, s2, first);
    defer t.allocator.free(repeat_bytes);
    const repeat_tree = try json.parse(t.allocator, repeat_bytes);
    defer repeat_tree.deinit();
    const repeat = try json.typed(model.Canonical, repeat_tree.arena.allocator(), repeat_tree.value);
    try t.expectEqual(.chat, repeat.session.?.kind);
    try t.expectEqualStrings("s1", repeat.session.?.id);
    const put_repeat = try resolver.withPrevious(t.allocator, input, descriptor, seed.provenance.receipt, 960, first);
    defer t.allocator.free(put_repeat);
    try t.expect(std.mem.indexOf(u8, put_repeat, "\"session\":{\"kind\":\"chat\",\"id\":\"s1\"}") != null);
    try t.expectError(error.InvalidIdentifier, resolver.withExperience(t.allocator, input, descriptor, seed.provenance.receipt, 900, 800, .{ .kind = .chat, .id = "" }, first));
}
