//! Migrated from inbed (Apache-2.0/MIT, commit 55c3172).
const std = @import("std");

const Vec8F32 = @Vector(8, f32);
const Vec16I8 = @Vector(16, i8);
const Vec16I32 = @Vector(16, i32);

pub fn dotF32(a: []const f32, b: []const f32) f32 {
    std.debug.assert(a.len == b.len);
    var acc0: Vec8F32 = @splat(0.0);
    var acc1: Vec8F32 = @splat(0.0);
    var i: usize = 0;
    const end16 = a.len & ~@as(usize, 15);
    while (i < end16) : (i += 16) {
        acc0 += @as(Vec8F32, a[i..][0..8].*) * @as(Vec8F32, b[i..][0..8].*);
        acc1 += @as(Vec8F32, a[i + 8 ..][0..8].*) * @as(Vec8F32, b[i + 8 ..][0..8].*);
    }
    const end8 = a.len & ~@as(usize, 7);
    if (i < end8) {
        acc0 += @as(Vec8F32, a[i..][0..8].*) * @as(Vec8F32, b[i..][0..8].*);
        i += 8;
    }
    var sum: f32 = @reduce(.Add, acc0 + acc1);
    while (i < a.len) : (i += 1) sum += a[i] * b[i];
    return sum;
}

/// Computes four dot products (r0..r3 with x) while sharing loads of x in SIMD registers.
pub fn dot4F32(r0: []const f32, r1: []const f32, r2: []const f32, r3: []const f32, x: []const f32) [4]f32 {
    const n = x.len;
    std.debug.assert(r0.len == n and r1.len == n and r2.len == n and r3.len == n);
    var a0: Vec8F32 = @splat(0.0);
    var a1: Vec8F32 = @splat(0.0);
    var a2: Vec8F32 = @splat(0.0);
    var a3: Vec8F32 = @splat(0.0);
    const end8 = n & ~@as(usize, 7);
    var i: usize = 0;
    while (i < end8) : (i += 8) {
        const vx: Vec8F32 = x[i..][0..8].*;
        a0 += @as(Vec8F32, r0[i..][0..8].*) * vx;
        a1 += @as(Vec8F32, r1[i..][0..8].*) * vx;
        a2 += @as(Vec8F32, r2[i..][0..8].*) * vx;
        a3 += @as(Vec8F32, r3[i..][0..8].*) * vx;
    }
    var out = [4]f32{ @reduce(.Add, a0), @reduce(.Add, a1), @reduce(.Add, a2), @reduce(.Add, a3) };
    while (i < n) : (i += 1) {
        const xv = x[i];
        out[0] += r0[i] * xv;
        out[1] += r1[i] * xv;
        out[2] += r2[i] * xv;
        out[3] += r3[i] * xv;
    }
    return out;
}

pub fn dotI8(a: []const i8, b: []const i8) i32 {
    std.debug.assert(a.len == b.len);
    var acc0: Vec16I32 = @splat(0);
    var acc1: Vec16I32 = @splat(0);
    var i: usize = 0;
    const end32 = a.len & ~@as(usize, 31);
    while (i < end32) : (i += 32) {
        const va0: Vec16I32 = @as(Vec16I8, a[i..][0..16].*);
        const vb0: Vec16I32 = @as(Vec16I8, b[i..][0..16].*);
        const va1: Vec16I32 = @as(Vec16I8, a[i + 16 ..][0..16].*);
        const vb1: Vec16I32 = @as(Vec16I8, b[i + 16 ..][0..16].*);
        acc0 += va0 * vb0;
        acc1 += va1 * vb1;
    }
    const end16 = a.len & ~@as(usize, 15);
    if (i < end16) {
        const va: Vec16I32 = @as(Vec16I8, a[i..][0..16].*);
        const vb: Vec16I32 = @as(Vec16I8, b[i..][0..16].*);
        acc0 += va * vb;
        i += 16;
    }
    var sum: i32 = @reduce(.Add, acc0 + acc1);
    while (i < a.len) : (i += 1) sum += @as(i32, a[i]) * @as(i32, b[i]);
    return sum;
}

pub fn hammingBin(a: []const u8, b: []const u8) u32 {
    std.debug.assert(a.len == b.len);
    var total: u32 = 0;
    const end = a.len & ~@as(usize, 7);
    var i: usize = 0;
    while (i < end) : (i += 8) {
        const wa = std.mem.readInt(u64, a[i..][0..8], .little);
        const wb = std.mem.readInt(u64, b[i..][0..8], .little);
        total += @popCount(wa ^ wb);
    }
    while (i < a.len) : (i += 1) total += @popCount(a[i] ^ b[i]);
    return total;
}

pub fn cosineBin(a: []const u8, b: []const u8, dim: usize) f32 {
    if (dim == 0) return 0.0;
    const need = dim / 8 + @intFromBool(dim % 8 != 0);
    std.debug.assert(a.len == b.len and a.len >= need);
    const full = dim / 8;
    var h: u32 = hammingBin(a[0..full], b[0..full]);
    const rem = dim % 8;
    if (rem != 0) {
        const shift: u3 = @intCast(rem);
        const mask: u8 = (@as(u8, 1) << shift) - 1;
        h += @popCount((a[full] ^ b[full]) & mask);
    }
    return 1.0 - 2.0 * @as(f32, @floatFromInt(h)) / @as(f32, @floatFromInt(dim));
}

pub fn l2NormF32(v: []const f32) f32 {
    const ss = dotF32(v, v);
    if (std.math.isNan(ss)) return ss;
    if (std.math.isInf(ss)) return scaledNormF32(v);
    if (ss <= 0.0) return 0.0;
    return @sqrt(ss);
}

pub fn normalizeInPlace(v: []f32) f32 {
    const norm = l2NormF32(v);
    if (!(norm > 0.0) or !std.math.isFinite(norm)) return norm;
    if (norm >= 1e37) {
        for (v) |*x| x.* /= norm;
        return norm;
    }
    const inv: f32 = 1.0 / norm;
    const inv_v: Vec8F32 = @splat(inv);
    const simd_end = v.len & ~@as(usize, 7);
    var i: usize = 0;
    while (i < simd_end) : (i += 8) {
        const scaled: [8]f32 = @as(Vec8F32, v[i..][0..8].*) * inv_v;
        v[i..][0..8].* = scaled;
    }
    while (i < v.len) : (i += 1) v[i] *= inv;
    return norm;
}

fn scaledNormF32(v: []const f32) f32 {
    var max_abs: f32 = 0.0;
    for (v) |x| {
        const ax = @abs(x);
        if (std.math.isNan(ax)) return ax;
        if (ax > max_abs) max_abs = ax;
    }
    if (max_abs == 0.0 or std.math.isInf(max_abs)) return max_abs;
    var sum: f64 = 0.0;
    const inv: f64 = 1.0 / @as(f64, max_abs);
    for (v) |x| {
        const s = @as(f64, x) * inv;
        sum += s * s;
    }
    return @floatCast(@as(f64, max_abs) * @sqrt(sum));
}
