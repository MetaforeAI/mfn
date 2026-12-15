//! The stored form of a record (stored format 2): content compressed losslessly or kept raw,
//! embedding kept as little-endian f32, every stated length bounded before allocation, and
//! corrupt stored bytes refused as corrupt storage.
const std = @import("std");
const t = std.testing;
const model = @import("../record.zig");
const stored = @import("stored.zig");
const deflate = @import("../storage/deflate.zig");
const body = @import("../storage/body.zig");
const json = @import("../protocol/json.zig");

const origin: model.ReceiptIdentity = .{
    .store_generation = "00000000-0000-4000-8000-000000000001",
    .writer_epoch = "00000000-0000-4000-8000-000000000002",
    .sequence = 7,
    .operation_id = "0199dab0-0000-7000-8000-000000000007",
};
const special = [_]f32{ 0.1, -0.0, 1.401298464324817e-45, std.math.floatMax(f32), -std.math.floatMin(f32), 3.0e-39 };

pub fn record(content: []const u8, values: []const f32) model.Canonical {
    return .{
        .format_version = 1,
        .content_revision = "7",
        .provenance = .{ .layer = 1, .receipt = origin },
        .memory = .{ .memory_id = "42", .content = content, .embedding = .{ .space_id = "caller", .values = values }, .tags = &.{"kept"}, .metadata = .{}, .retention = .{ .pinned = false, .expires_at_us = null } },
        .created_at_us = 123,
        .occurred_at_us = 123,
        .last_accessed_at_us = 123,
        .access_count = 0,
        .attention = .{ .activation = 1, .updated_at_us = 123, .half_life_us = 604_800_000_000 },
        .telemetry_receipt = origin,
    };
}

/// Encodes, checks the stored choice, decodes, and checks every byte and bit came back.
fn roundTrip(content: []const u8, values: []const f32) !stored.Content {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const encoded = try stored.encode(a, "p", record(content, values));
    const parsed = try json.parse(a, encoded.json);
    const header = (try json.typed(stored.Put, a, parsed.value)).record.memory.content;
    try t.expectEqual(content.len, header.length);
    try t.expectEqual(header.stored_length + values.len * 4, encoded.attachment.len);
    if (header.encoding == .deflate) try t.expect(header.stored_length < content.len) else try t.expectEqual(content.len, header.stored_length);
    const back = try stored.decode(a, parsed.value, encoded.attachment);
    try t.expectEqualSlices(u8, content, back.record.memory.content);
    try t.expectEqualSlices(u8, std.mem.sliceAsBytes(values), std.mem.sliceAsBytes(back.record.memory.embedding.values));
    try t.expectEqualStrings("p", back.pool_id);
    try back.record.validate();
    return header;
}

const pattern = "one sentence of twelve words said over and over again here. ";

fn fill(kind: usize, random: std.Random, out: []u8) void {
    const words = [_][]const u8{ "the ", "river ", "carried ", "a ", "letter ", "past ", "quiet ", "houses ", "and ", "nobody ", "read ", "it " };
    switch (kind) {
        0 => for (out, 0..) |*byte, index| {
            byte.* = pattern[index % pattern.len];
        },
        1 => {
            var at: usize = 0;
            while (at < out.len) {
                const word = words[random.uintLessThan(usize, words.len)];
                const take = @min(word.len, out.len - at);
                @memcpy(out[at..][0..take], word[0..take]);
                at += take;
            }
        },
        2 => random.bytes(out),
        else => {
            // Half random, half repeated: the compressor mixes stored and compressed blocks.
            random.bytes(out[0 .. out.len / 2]);
            fill(0, random, out[out.len / 2 ..]);
        },
    }
}

test "stored content comes back byte for byte for every length up to 4100 and each kind" {
    var prng = std.Random.DefaultPrng.init(17);
    var buffer: [4100]u8 = undefined;
    for (1..buffer.len + 1) |length| {
        for (0..4) |kind| {
            fill(kind, prng.random(), buffer[0..length]);
            _ = try roundTrip(buffer[0..length], &special);
        }
    }
}

test "stored content comes back at window edges, at 1 MiB and at the content limit" {
    var prng = std.Random.DefaultPrng.init(23);
    const lengths = [_]usize{ 32767, 32768, 32769, 65535, 65536, 65537, 1 << 20, deflate.max_content_bytes };
    const buffer = try t.allocator.alloc(u8, deflate.max_content_bytes);
    defer t.allocator.free(buffer);
    for (lengths) |length| {
        for (0..4) |kind| {
            fill(kind, prng.random(), buffer[0..length]);
            const header = try roundTrip(buffer[0..length], &special);
            try t.expectEqual(kind != 2, header.encoding == .deflate);
        }
    }
}

test "repetitive text is stored deflated and small; random bytes are stored raw" {
    var buffer: [6000]u8 = undefined;
    var prng = std.Random.DefaultPrng.init(5);
    fill(0, prng.random(), &buffer);
    const repetitive = try roundTrip(&buffer, &special);
    try t.expectEqual(stored.Encoding.deflate, repetitive.encoding);
    try t.expect(repetitive.stored_length < 200);
    fill(2, prng.random(), buffer[0..500]);
    const random = try roundTrip(buffer[0..500], &special);
    try t.expectEqual(stored.Encoding.raw, random.encoding);
    try t.expectEqual(@as(u64, 500), random.stored_length);
}

/// The stored JSON of `content` with `change` applied to its content header, decoded against `attachment`.
fn decodeChanged(a: std.mem.Allocator, content: []const u8, change: anytype, attachment: ?[]const u8) !void {
    const encoded = try stored.encode(a, "p", record(content, &special));
    const parsed = try json.parse(a, encoded.json);
    const header = parsed.value.object.getPtr("record").?.object.getPtr("memory").?.object.getPtr("content").?;
    header.object.getPtr(change[0]).?.* = .{ .number_string = change[1] };
    _ = try stored.decode(a, parsed.value, attachment orelse encoded.attachment);
}

test "a stated length over the content limit is refused before anything is allocated" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const over = std.fmt.comptimePrint("{d}", .{deflate.max_content_bytes + 1});
    try t.expectError(error.CorruptStorage, decodeChanged(arena.allocator(), "abcabcabcabcabcabcabc", .{ "length", over }, null));
    var failing = std.testing.FailingAllocator.init(t.allocator, .{ .fail_index = 0 });
    try t.expectError(error.CorruptStorage, deflate.inflate(failing.allocator(), "x", deflate.max_content_bytes + 1));
    try t.expectEqual(@as(usize, 0), failing.allocations);
    try t.expectError(error.CorruptStorage, decodeChanged(arena.allocator(), "abcabcabcabcabcabcabc", .{ "length", "0" }, null));
    try t.expectError(error.CorruptStorage, decodeChanged(arena.allocator(), "abcabcabcabcabcabcabc", .{ "stored_length", "999999" }, null));
    try t.expectError(error.CorruptStorage, decodeChanged(arena.allocator(), "abcabcabcabcabcabcabc", .{ "crc32", "1" }, null));
}

test "stated lengths that disagree with the stored bytes are corrupt" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const text = "abcabcabcabcabcabcabcabcabcabcabcabcabcabc";
    try t.expectError(error.CorruptStorage, decodeChanged(a, text, .{ "length", "43" }, null));
    try t.expectError(error.CorruptStorage, decodeChanged(a, text, .{ "length", "41" }, null));
    const encoded = try stored.encode(a, "p", record(text, &special));
    try t.expectError(error.CorruptStorage, decodeChanged(a, text, .{ "crc32", "0" }, encoded.attachment[0 .. encoded.attachment.len - 1]));
    const longer = try std.mem.concat(a, u8, &.{ encoded.attachment, "x" });
    try t.expectError(error.CorruptStorage, decodeChanged(a, text, .{ "crc32", "0" }, longer));
}

test "a flipped bit of compressed content fails as corrupt storage or still gives the exact content" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    var buffer: [3000]u8 = undefined;
    var prng = std.Random.DefaultPrng.init(9);
    fill(1, prng.random(), &buffer);
    const encoded = try stored.encode(a, "p", record(&buffer, &special));
    const parsed = try json.parse(a, encoded.json);
    const header = (try json.typed(stored.Put, a, parsed.value)).record.memory.content;
    try t.expectEqual(stored.Encoding.deflate, header.encoding);
    const kept = encoded.attachment[0..header.stored_length];
    for (0..kept.len * 8) |bit| {
        const copy = try a.dupe(u8, encoded.attachment);
        copy[bit / 8] ^= @as(u8, 1) << @intCast(bit % 8);
        // A bit no decoder reads (final-byte padding) changes nothing; any other change is caught.
        if (stored.decode(a, parsed.value, copy)) |back| {
            try t.expectEqualSlices(u8, &buffer, back.record.memory.content);
        } else |err| try t.expectEqual(error.CorruptStorage, err);
    }
}

test "a truncated, extended or misstated compressed payload fails as corrupt storage" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    var buffer: [3000]u8 = undefined;
    var prng = std.Random.DefaultPrng.init(9);
    fill(1, prng.random(), &buffer);
    const kept = (try deflate.compress(a, &buffer)).?;
    const length: u64 = buffer.len;
    try t.expectEqualSlices(u8, &buffer, try deflate.inflate(a, kept, length));
    for (0..kept.len) |cut| try t.expectError(error.CorruptStorage, deflate.inflate(a, kept[0..cut], length));
    const trailing = try std.mem.concat(a, u8, &.{ kept, "\x00" });
    try t.expectError(error.CorruptStorage, deflate.inflate(a, trailing, length));
    try t.expectError(error.CorruptStorage, deflate.inflate(a, kept, length - 1));
    try t.expectError(error.CorruptStorage, deflate.inflate(a, kept, length + 1));
}

test "the decoder reads RFC 1951 stored, fixed and dynamic blocks" {
    const stored_block = [_]u8{ 0x01, 0x0c, 0x00, 0xf3, 0xff } ++ "Hello world\n".*;
    const fixed_block = [_]u8{ 0xf3, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0x28, 0xcf, 0x2f, 0xca, 0x49, 0xe1, 0x02, 0x00 };
    const dynamic_block = [_]u8{ 0x3d, 0xc6, 0x39, 0x11, 0x00, 0x00, 0x0c, 0x02, 0x30, 0x2b, 0xb5, 0x52, 0x1e, 0xff, 0x96, 0x38, 0x16, 0x96, 0x5c, 0x1e, 0x94, 0xcb, 0x6d, 0x01 };
    const cases = [_]struct { []const u8, []const u8 }{ .{ &stored_block, "Hello world\n" }, .{ &fixed_block, "Hello world\n" }, .{ &dynamic_block, "ABCDEABCD ABCDEABCD" } };
    for (cases) |case| {
        const back = try deflate.inflate(t.allocator, case[0], case[1].len);
        defer t.allocator.free(back);
        try t.expectEqualStrings(case[1], back);
        for (0..case[0].len) |cut| try t.expectError(error.CorruptStorage, deflate.inflate(t.allocator, case[0][0..cut], case[1].len));
    }
}

test "random bytes given as a compressed payload never crash the decoder" {
    var prng = std.Random.DefaultPrng.init(31);
    var input: [512]u8 = undefined;
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    for (0..20_000) |round| {
        const length = 1 + prng.random().uintLessThan(usize, input.len);
        prng.random().bytes(input[0..length]);
        if (deflate.inflate(arena.allocator(), input[0..length], 1 + round % 4096)) |_| {} else |err| try t.expectEqual(error.CorruptStorage, err);
        if (round % 512 == 0) _ = arena.reset(.retain_capacity);
    }
}

test "a stored body of format 1 (bare JSON) is outdated; a malformed one is corrupt" {
    try t.expectError(error.OutdatedStoreFormat, body.split("{\"format_version\":1}"));
    try t.expectError(error.CorruptStorage, body.split(""));
    try t.expectError(error.CorruptStorage, body.split("\x03\x01\x00\x00\x00{"));
    try t.expectError(error.CorruptStorage, body.split("\x02\x09\x00\x00\x00{}"));
    try t.expectError(error.CorruptStorage, body.split("\x02\x00\x00\x00\x00{}"));
    const parts = try body.split("\x02\x02\x00\x00\x00{}tail");
    try t.expectEqualStrings("{}", parts.json);
    try t.expectEqualStrings("tail", parts.attachment);
}

test "only a memory put carries an attachment; a put of another format is unsupported" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const effect = @import("effect.zig");
    const pool = try json.parse(a, "{\"format_version\":1,\"kind\":\"pool_delete\",\"pool_id\":\"p\"}");
    try t.expectError(error.CorruptStorage, effect.decode(a, pool.value, "x"));
    _ = try effect.decode(a, pool.value, "");
    const encoded = try stored.encode(a, "p", record("hello", &special));
    const parsed = try json.parse(a, encoded.json);
    parsed.value.object.getPtr("format_version").?.* = .{ .number_string = "1" };
    try t.expectError(error.UnsupportedStorage, effect.decode(a, parsed.value, encoded.attachment));
}

test "only a well-formed stored pool with an unrecognized mode is unsupported" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const decode = @import("effect.zig").decode;
    const pool = try json.parse(a, "{\"format_version\":1,\"kind\":\"pool_put\",\"pool_id\":\"p\",\"descriptor\":{\"capacity\":4,\"vector_space\":{\"id\":\"space\",\"dimensions\":2,\"mode\":\"caller\"}}}");
    try t.expectEqual(.caller, (try decode(a, pool.value, "")).pool_put.descriptor.vector_space.mode);
    const descriptor = pool.value.object.getPtr("descriptor").?;
    const mode = descriptor.object.getPtr("vector_space").?.object.getPtr("mode").?;
    for ([_]std.json.Value{ .{ .number_string = "0.5" }, .{ .string = "0" } }) |malformed| {
        mode.* = malformed;
        try t.expectError(error.CorruptStorage, decode(a, pool.value, ""));
    }
    mode.* = .{ .string = "retired_mode" };
    try t.expectError(error.UnsupportedStorage, decode(a, pool.value, ""));
    descriptor.object.getPtr("capacity").?.* = .{ .number_string = "0" };
    try t.expectError(error.CorruptStorage, decode(a, pool.value, ""));
}

test "stored format 2 preserves distinct occurred_at_us and defaults legacy records to created_at_us" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    var rec = record("historical memory", &special);
    rec.created_at_us = 1_792_200_000_000_000;
    rec.occurred_at_us = 1_680_000_000_000_000;
    rec.last_accessed_at_us = rec.created_at_us;
    rec.attention.updated_at_us = rec.created_at_us;
    const encoded = try stored.encode(a, "p", rec);
    try t.expect(std.mem.indexOf(u8, encoded.json, "\"occurred_at_us\":1680000000000000") != null);
    const parsed = try json.parse(a, encoded.json);
    const back = try stored.decode(a, parsed.value, encoded.attachment);
    try t.expectEqual(rec.created_at_us, back.record.created_at_us);
    try t.expectEqual(rec.occurred_at_us, back.record.occurred_at_us);
    const rec_obj = &parsed.value.object.getPtr("record").?.object;
    _ = rec_obj.swapRemove("occurred_at_us");
    const legacy = try stored.decode(a, parsed.value, encoded.attachment);
    try t.expectEqual(rec.created_at_us, legacy.record.created_at_us);
    try t.expectEqual(rec.created_at_us, legacy.record.occurred_at_us);
    try rec_obj.put(a, "occurred_at_us", .null);
    try t.expectError(error.InvalidJson, stored.decode(a, parsed.value, encoded.attachment));
    try rec_obj.put(a, "occurred_at_us", .{ .string = "1680000000000000" });
    try t.expectError(error.InvalidJson, stored.decode(a, parsed.value, encoded.attachment));
}

test "stored format 2 omits null session, round-trips present session, and decodes legacy frames as null" {
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const plain_enc = try stored.encode(a, "p", record("plain memory", &special));
    try t.expect(std.mem.indexOf(u8, plain_enc.json, "\"session\"") == null);
    const plain_parsed = try json.parse(a, plain_enc.json);
    const plain_back = try stored.decode(a, plain_parsed.value, plain_enc.attachment);
    try t.expect(plain_back.record.session == null);
    var rec = record("session memory", &special);
    rec.session = .{ .kind = .room, .id = "room-7" };
    const encoded = try stored.encode(a, "p", rec);
    try t.expect(std.mem.indexOf(u8, encoded.json, "\"session\":{\"kind\":\"room\",\"id\":\"room-7\"}") != null);
    const parsed = try json.parse(a, encoded.json);
    const back = try stored.decode(a, parsed.value, encoded.attachment);
    try t.expectEqual(.room, back.record.session.?.kind);
    try t.expectEqualStrings("room-7", back.record.session.?.id);
    const rec_obj = &parsed.value.object.getPtr("record").?.object;
    _ = rec_obj.swapRemove("session");
    const legacy = try stored.decode(a, parsed.value, encoded.attachment);
    try t.expect(legacy.record.session == null);
    try rec_obj.put(a, "session", .{ .string = "room-7" });
    try t.expectError(error.InvalidJson, stored.decode(a, parsed.value, encoded.attachment));
}
