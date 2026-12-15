//! Whole-pool caller-vector cosine scans, single thread. Store-level timing only:
//! no socket, envelope, encoding or journal; not native/performance qualification.
const std = @import("std");
const Registry = @import("v2/store/state.zig").Registry;
const support = @import("v2/store/test_support.zig");
const time = @import("platform/time.zig");
const dimensions = 768;
const queries = 64;

pub fn main() !void {
    for ([_]usize{ 1000, 10_000, 100_000 }) |size| try run(std.heap.c_allocator, size);
}

fn run(a: std.mem.Allocator, size: usize) !void {
    const registry = try Registry.create(a, 1024 * 1024 * 1024);
    defer registry.deinit();
    try support.createPoolSpace(registry, "p", size, .{ .id = "wide", .dimensions = dimensions, .mode = .caller });
    var prng = std.Random.DefaultPrng.init(size);
    const before = (try registry.stats(support.deadline())).charged_bytes;
    try fill(a, registry, prng.random(), size);
    const charged = (try registry.stats(support.deadline())).charged_bytes - before;
    const samples = try a.alloc(u64, queries);
    defer a.free(samples);
    var query: [dimensions]f32 = undefined;
    for (samples) |*sample| {
        randomize(prng.random(), &query);
        const input: @import("v2/protocol/private.zig").Nearest = .{ .embedding = .{ .space_id = "wide", .values = &query }, .limit = 10, .minimum_score = -1 };
        const start = time.nanoTimestamp();
        const found = try registry.nearest("p", input, start + 30 * std.time.ns_per_s);
        sample.* = @intCast(time.nanoTimestamp() - start);
        if (found.records_examined != size or found.count != 10) return error.IncompleteScan;
    }
    std.mem.sort(u64, samples, {}, std.sort.asc(u64));
    std.debug.print("nearest size={d} dimensions={d} queries={d} p50_us={d:.1} p95_us={d:.1} max_us={d:.1} charged_bytes_per_record={d} embedding_value_bytes_per_record={d}\n", .{
        size,           dimensions,                queries, micros(samples[queries / 2]), micros(samples[queries * 95 / 100]), micros(samples[queries - 1]),
        charged / size, dimensions * @sizeOf(f32),
    });
}

fn fill(a: std.mem.Allocator, registry: *Registry, random: std.Random, size: usize) !void {
    var values: [dimensions]f32 = undefined;
    var content: [32]u8 = undefined;
    for (1..size + 1) |id| {
        randomize(random, &values);
        const body = try support.canonicalWith(a, id, try std.fmt.bufPrint(&content, "record {d}", .{id}), id, "wide", &values);
        defer a.free(body);
        var tx = try registry.begin(support.deadline());
        defer tx.deinit();
        try tx.preparePut("p", body);
        tx.apply();
    }
}

fn randomize(random: std.Random, values: []f32) void {
    for (values) |*value| value.* = random.float(f32) * 2 - 1;
}

fn micros(nanoseconds: u64) f64 {
    return @as(f64, @floatFromInt(nanoseconds)) / 1000;
}
