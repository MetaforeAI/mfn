//! Migrated from inbed (Apache-2.0/MIT, commit 55c3172).
const std = @import("std");
const types = @import("types.zig");
const simd = @import("simd.zig");

/// Computes the damped Gram-Schmidt novelty residual:
/// `out = norm(curr - lambda * dot(curr, prev) * prev)`.
/// Falls back to `f64` dot accumulation if the `f32` dot overflows.
pub fn dampedGramSchmidt(
    curr: []const f32,
    prev: []const f32,
    lambda: f32,
    out: []f32,
) types.Error!void {
    if (curr.len == 0 or prev.len != curr.len or out.len != curr.len) return error.InvalidArg;
    if (!(lambda >= 0.0 and lambda <= 1.0)) return error.InvalidArg;
    if (!allFinite(curr) or !allFinite(prev)) return error.InvalidArg;
    if (lambda == 0.0) {
        for (out, curr) |*dst, c| dst.* = c;
        _ = simd.normalizeInPlace(out);
        return;
    }
    const raw_dot = simd.dotF32(curr, prev);
    const dot_val: f64 = if (std.math.isFinite(raw_dot)) raw_dot else dotF64(curr, prev);
    const coeff: f64 = @as(f64, lambda) * dot_val;
    for (out, curr, prev) |*dst, c, p| {
        const diff = @as(f64, c) - coeff * @as(f64, p);
        dst.* = @floatCast(diff);
    }
    _ = simd.normalizeInPlace(out);
}

fn allFinite(xs: []const f32) bool {
    for (xs) |v| {
        if (!std.math.isFinite(v)) return false;
    }
    return true;
}

fn dotF64(a: []const f32, b: []const f32) f64 {
    var sum: f64 = 0.0;
    for (a, b) |x, y| {
        sum += @as(f64, x) * @as(f64, y);
    }
    return sum;
}
