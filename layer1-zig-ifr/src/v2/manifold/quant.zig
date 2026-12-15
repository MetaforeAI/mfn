//! Migrated from inbed (Apache-2.0/MIT, commit 55c3172).
const std = @import("std");
const types = @import("types.zig");
const simd = @import("simd.zig");

const SCALE_BYTES: usize = 4;

pub fn quantizeI8Row(src: []const f32, out_row: []u8) types.Error!void {
    if (out_row.len < SCALE_BYTES or out_row.len - SCALE_BYTES != src.len) {
        return error.InvalidArg;
    }
    var max_abs: f32 = 0.0;
    for (src) |v| {
        if (!std.math.isFinite(v)) return error.InvalidArg;
        const av = @abs(v);
        if (av > max_abs) max_abs = av;
    }
    const raw_scale: f32 = max_abs / 127.0;
    const scale: f32 = if (raw_scale > 0.0) raw_scale else 1.0;
    writeF32Le(out_row[0..SCALE_BYTES], scale);
    for (src, 0..) |v, i| {
        const scaled = std.math.clamp(v / scale, -127.0, 127.0);
        const q: i8 = @intFromFloat(@round(scaled));
        out_row[SCALE_BYTES + i] = @bitCast(q);
    }
}

pub fn dequantizeI8Row(row: []const u8, out: []f32) types.Error!void {
    if (row.len < SCALE_BYTES or row.len - SCALE_BYTES != out.len) {
        return error.InvalidArg;
    }
    const scale = readF32Le(row[0..SCALE_BYTES]);
    if (!std.math.isFinite(scale)) return error.InvalidArg;
    for (row[SCALE_BYTES..], out) |b, *dst| {
        const q: i8 = @bitCast(b);
        dst.* = @as(f32, @floatFromInt(q)) * scale;
    }
}

pub fn dotI8Rows(row_a: []const u8, row_b: []const u8) types.Error!f32 {
    if (row_a.len != row_b.len or row_a.len < SCALE_BYTES + 1) {
        return error.InvalidArg;
    }
    const scale_a = readF32Le(row_a[0..SCALE_BYTES]);
    const scale_b = readF32Le(row_b[0..SCALE_BYTES]);
    if (!std.math.isFinite(scale_a) or !std.math.isFinite(scale_b)) {
        return error.InvalidArg;
    }
    const qa = std.mem.bytesAsSlice(i8, row_a[SCALE_BYTES..]);
    const qb = std.mem.bytesAsSlice(i8, row_b[SCALE_BYTES..]);
    const acc = simd.dotI8(qa, qb);
    const prod = @as(f64, @floatFromInt(acc)) * @as(f64, scale_a) * @as(f64, scale_b);
    return @floatCast(prod);
}

pub fn sliceMrlNormalize(src: []const f32, out_coarse: []f32) types.Error!void {
    if (out_coarse.len == 0 or out_coarse.len > src.len) return error.InvalidArg;
    const prefix = src[0..out_coarse.len];
    for (prefix) |v| {
        if (!std.math.isFinite(v)) return error.InvalidArg;
    }
    for (out_coarse, prefix) |*dst, v| dst.* = v;
    _ = simd.normalizeInPlace(out_coarse);
}

pub fn quantizeBin1(src: []const f32, out_bytes: []u8) types.Error!void {
    const need = src.len / 8 + @intFromBool(src.len % 8 != 0);
    if (out_bytes.len != need) return error.InvalidArg;
    for (src) |v| {
        if (std.math.isNan(v)) return error.InvalidArg;
    }
    @memset(out_bytes, 0);
    for (src, 0..) |v, j| {
        if (v >= 0.0) {
            const bit: u3 = @intCast(j & 7);
            out_bytes[j >> 3] |= @as(u8, 1) << bit;
        }
    }
}

pub fn encodeF16Row(src: []const f32, out_row: []u8) types.Error!void {
    if (out_row.len != src.len * 2) return error.InvalidArg;
    for (src, 0..) |v, i| {
        const h: f16 = @floatCast(v);
        const bits: u16 = @bitCast(h);
        std.mem.writeInt(u16, out_row[i * 2 ..][0..2], bits, .little);
    }
}

pub fn decodeF16Row(row: []const u8, out: []f32) types.Error!void {
    if (row.len != out.len * 2) return error.InvalidArg;
    for (out, 0..) |*dst, i| {
        const bits = std.mem.readInt(u16, row[i * 2 ..][0..2], .little);
        const h: f16 = @bitCast(bits);
        dst.* = @floatCast(h);
    }
}

pub fn decodeSlabRow(hdr: *const types.SlabHeader, raw: []const u8, out: []f32) types.Error!void {
    if (out.len != hdr.dim or raw.len != hdr.row_bytes) return error.AxisContractMismatch;
    const dt = std.enums.fromInt(types.DType, hdr.dtype) orelse return error.CorruptSlabHeader;
    switch (dt) {
        .i8 => try dequantizeI8Row(raw, out),
        .f16 => try decodeF16Row(raw, out),
        .f32 => {
            if (raw.len != out.len * 4) return error.AxisContractMismatch;
            for (out, 0..) |*dst, i| dst.* = readF32Le(raw[i * 4 ..][0..4]);
        },
        else => return error.InvalidArg,
    }
}

fn writeF32Le(dst: *[4]u8, v: f32) void {
    const bits: u32 = @bitCast(v);
    std.mem.writeInt(u32, dst, bits, .little);
}

fn readF32Le(src: *const [4]u8) f32 {
    return @bitCast(std.mem.readInt(u32, src, .little));
}
