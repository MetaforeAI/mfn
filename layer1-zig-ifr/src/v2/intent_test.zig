const std = @import("std");
const testing = std.testing;
const intent = @import("intent.zig");

test "cross-language canonical bytes and hashes" {
    const parsed = try std.json.parseFromSlice(std.json.Value, testing.allocator, @embedFile("intent-fixtures.json"), .{ .parse_numbers = false });
    defer parsed.deinit();
    const cases = parsed.value.object.get("intents").?.array.items;
    try testing.expect(cases.len >= 5);
    for (cases) |case| {
        const item = case.object.get("value").?;
        const encoded = try intent.encode(testing.allocator, item);
        defer testing.allocator.free(encoded);
        const hex = case.object.get("bytes_hex").?.string;
        const expected = try testing.allocator.alloc(u8, hex.len / 2);
        defer testing.allocator.free(expected);
        _ = try std.fmt.hexToBytes(expected, hex);
        try testing.expectEqualSlices(u8, expected, encoded);
        const hash = try intent.hash(testing.allocator, item);
        const hash_hex = std.fmt.bytesToHex(hash, .lower);
        try testing.expectEqualStrings(case.object.get("sha256").?.string, &hash_hex);
    }
}

test "intent invalid utf8 nonfinite and oversized data fail closed" {
    for ([_]std.json.Value{
        .{ .float = std.math.inf(f64) },
        .{ .float = std.math.nan(f64) },
        .{ .string = "\xff" },
    }) |item| {
        try testing.expectError(error.InvalidIntent, intent.encode(testing.allocator, item));
    }
    const text = try testing.allocator.alloc(u8, intent.max_bytes);
    defer testing.allocator.free(text);
    @memset(text, 'x');
    try testing.expectError(error.InvalidIntent, intent.encode(testing.allocator, .{ .string = text }));
}

test "common response fixtures retain escapes and full precision integers" {
    const parsed = try std.json.parseFromSlice(std.json.Value, testing.allocator, @embedFile("intent-fixtures.json"), .{ .parse_numbers = false });
    defer parsed.deinit();
    const responses = parsed.value.object.get("responses").?.array.items;
    try testing.expectEqual(13, responses.len);
    for (responses) |response| {
        try testing.expectEqualStrings("2", response.object.get("version").?.number_string);
        try testing.expectEqualStrings("fixture", response.object.get("request_id").?.string);
        const status = response.object.get("status").?.string;
        try testing.expectEqual(std.mem.eql(u8, status, "error"), response.object.contains("error"));
        if (response.object.get("receipts")) |receipts| {
            for (receipts.array.items) |receipt| try checkReceipt(receipt);
        }
    }
    try testing.expectEqualStrings("🧠\n\"\\", responses[0].object.get("result").?.object.get("text").?.string);
    const receipt = responses[1].object.get("receipts").?.array.items[0];
    try testing.expectEqualStrings("9007199254740993", receipt.object.get("sequence").?.number_string);
}

fn checkReceipt(receipt: std.json.Value) !void {
    try testing.expectEqualStrings("9007199254740993", receipt.object.get("sequence").?.number_string);
    try testing.expectEqualStrings("01a16380-0000-7000-8000-000000000001", receipt.object.get("operation_id").?.string);
}
