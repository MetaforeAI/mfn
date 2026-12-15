const std = @import("std");
const t = std.testing;
const request = @import("request.zig");
const json = @import("json.zig");
const actions = @import("action.zig");
const normalized = @import("normalized.zig");
const intent = @import("../intent.zig");
const operation_id = "0199dab0-0000-7000-8000-000000000001";
const now_us = 1760310591488000;

test "every layer1 shared operation fixture decodes once and normalizes MFN-CI2" {
    const fixtures = try json.parse(t.allocator, @embedFile("fixtures.json"));
    defer fixtures.deinit();
    var supported: usize = 0;
    for (fixtures.value.object.get("requests").?.array.items) |case| {
        const bytes = try std.json.Stringify.valueAlloc(t.allocator, case.object.get("request").?, .{});
        defer t.allocator.free(bytes);
        if (!case.object.get("supported").?.bool) {
            try t.expectError(error.UnsupportedOperation, decodedRequest(t.allocator, bytes, now_us));
            continue;
        }
        const decoded = try decodedRequest(t.allocator, bytes, now_us);
        defer decoded.deinit();
        const value = try normalized.layerIntent(decoded.owner.arena.allocator(), decoded);
        const hash = try intent.hash(t.allocator, value);
        try t.expectEqualStrings(case.object.get("sha256").?.string, &std.fmt.bytesToHex(hash, .lower));
        supported += 1;
    }
    try t.expectEqual(17, supported);
}

test "common invalid payloads never cross layer1 validation" {
    const fixtures = try json.parse(t.allocator, @embedFile("fixtures.json"));
    defer fixtures.deinit();
    for (fixtures.value.object.get("invalid_payloads").?.array.items) |case| {
        const tag = std.meta.stringToEnum(actions.Tag, case.object.get("operation").?.string) orelse continue;
        var arena = std.heap.ArenaAllocator.init(t.allocator);
        defer arena.deinit();
        if (actions.decode(arena.allocator(), tag, case.object.get("payload").?)) |_| {
            return error.InvalidPayloadAccepted;
        } else |_| {}
    }
}

test "wire escaping numbers duplicate keys and wrong envelope fields reject" {
    for ([_][]const u8{
        "{\"version\":2,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{},\"extra\":1}",
        "{\"version\":2,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{\"a\":1,\"a\":2}}",
        "{\"version\":2,\"version\":2,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{}}",
        "{\"version\":\"2\",\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{}}",
        "{\"version\":2,\"request_id\":\"x\",\"operation\":\"pool.list\",\"payload\":{\"top_k\":\"10\"}}",
        "{\"version\":2,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{},\"durability\":\"accepted\"}",
        "{\"version\":1,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{}}",
        "{\"version\":2,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{},\"pool_id\":\"a\"}",
        "{\"version\":2,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{},\"timeout_ms\":0}",
        "{\"version\":2,\"request_id\":\"x\",\"operation\":\"ping\",\"payload\":{},\"timeout_ms\":30001}",
        "{\"version\":2,\"request_id\":\"\\ud800\",\"operation\":\"ping\",\"payload\":{}}",
    }) |bytes| try rejects(bytes);
}

test "omitted request defaults and f32 promotion retain precise identity" {
    const raw = "{\"version\":2,\"request_id\":\"x\",\"operation\":\"memory.put\",\"pool_id\":\"a\",\"operation_id\":\"" ++ operation_id ++ "\",\"payload\":{\"memory_id\":\"18446744073709551615\",\"content\":\"literal \\\\\\\" 🧠\"}}";
    const decoded = try decodedRequest(t.allocator, raw, now_us);
    defer decoded.deinit();
    const put = decoded.action.@"memory.put";
    try t.expectEqualStrings("18446744073709551615", put.memory_id);
    try t.expect(!put.retention.pinned and put.retention.expires_at_us == null);
    try t.expectEqual(0, put.tags.len);
    try t.expectEqual(0, put.metadata.map.count());
    try t.expectEqual(5_000_000_123, decoded.deadline(123));
    try t.expectError(error.ExpiredOperation, decodedRequest(t.allocator, raw, now_us + 605_800_000_000));
    try t.expectError(error.FutureOperation, decodedRequest(t.allocator, raw, 0));
}

test "request decoder allocation failures release every intermediate owner" {
    try t.checkAllAllocationFailures(t.allocator, parseFailure, .{});
}

test "escaped duplicate keys and quoted vector coordinates reject without rewriting" {
    const prefix = "{\"version\":2,\"request_id\":\"x\",\"operation\":\"memory.put\",\"pool_id\":\"a\",\"operation_id\":\"" ++ operation_id ++ "\",\"payload\":{\"memory_id\":\"1\",\"content\":\"text\",";
    try rejects(prefix ++ "\"metadata\":{\"x\":\"one\",\"\\u0078\":\"two\"}}}");
    try rejects(prefix ++ "\"embedding\":{\"space_id\":\"f\",\"values\":[\"0.6\",0.8]}}}");
    try rejects(prefix ++ "\"embedding\":{\"space_id\":\"f\",\"values\":[1e100,1]}}}");
}

test "typed rejection keeps authentic correlation and never manufactures receipts" {
    const result = try request.decode(t.allocator, "{\"version\":2,\"request_id\":\"original\",\"operation\":\"memory.peek\",\"pool_id\":\"a\",\"payload\":{\"memory_id\":\"0\"}}", now_us);
    switch (result) {
        .request => |decoded| {
            decoded.deinit();
            return error.InvalidRequestAccepted;
        },
        .rejection => |rejection| {
            defer rejection.deinit();
            const response = rejection.response();
            try response.validateFor("original");
            try t.expectEqualStrings("invalid_request", response.@"error".?.code);
            try t.expect(!response.@"error".?.retryable);
            try t.expectEqual(0, response.receipts.len);
        },
    }
    try t.expectError(error.InvalidIdentifier, request.decode(t.allocator, "{\"version\":2,\"request_id\":\"bad id\",\"operation\":\"ping\",\"payload\":{}}", now_us));
}

fn parseFailure(a: std.mem.Allocator) !void {
    const bytes = "{\"version\":2,\"request_id\":\"x\",\"operation\":\"memory.put\",\"pool_id\":\"a\",\"operation_id\":\"" ++ operation_id ++ "\",\"payload\":{\"memory_id\":\"1\",\"content\":\"🧠 \\n \\\"\",\"embedding\":{\"space_id\":\"f\",\"values\":[0.1,-0.0,1.401298464324817e-45]}}}";
    const decoded = try decodedRequest(a, bytes, now_us);
    defer decoded.deinit();
    const values = decoded.action.@"memory.put".embedding.?.values;
    try t.expectEqual(@as(u32, 0x80000000), @as(u32, @bitCast(values[1])));
    try t.expectEqual(@as(u32, 1), @as(u32, @bitCast(values[2])));
    const item = try normalized.layerIntent(decoded.owner.arena.allocator(), decoded);
    const actual = try intent.hash(a, item);
    _ = actual;
}

fn decodedRequest(a: std.mem.Allocator, body: []const u8, at_us: u64) !request.Request {
    const decoded = try request.decode(a, body, at_us);
    if (decoded == .request) return decoded.request;
    defer decoded.rejection.deinit();
    return decoded.rejection.cause;
}

fn rejects(bytes: []const u8) !void {
    if (decodedRequest(t.allocator, bytes, now_us)) |decoded| {
        decoded.deinit();
        return error.InvalidRequestAccepted;
    } else |_| {}
}
