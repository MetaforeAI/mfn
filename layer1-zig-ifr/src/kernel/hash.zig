//! Historical IFR 64-bit hash, with every tail byte mixed. Not memory identity.
const std = @import("std");
const c1: u64 = 0x87c37b91114253d5;
const c2: u64 = 0x4cf5ad432745937f;

pub fn murmurHash3(comptime seed: u32) fn ([]const u8) u64 {
    return struct {
        fn hash(data: []const u8) u64 {
            return hashSeed(data, seed);
        }
    }.hash;
}

pub fn hashSeed(data: []const u8, seed: u32) u64 {
    var h: u64 = seed;
    const blocks = data.len / 8;
    for (0..blocks) |index| {
        const word = std.mem.readInt(u64, data[index * 8 ..][0..8], .little);
        h ^= mix(word);
        h = std.math.rotl(u64, h, 27) *% 5 +% 0x52dce729;
    }
    const tail = data[blocks * 8 ..];
    var word: u64 = 0;
    for (tail, 0..) |byte, index| word |= @as(u64, byte) << @as(u6, @intCast(index * 8));
    if (tail.len != 0) h ^= mix(word);
    h ^= data.len;
    h ^= h >> 33;
    h *%= 0xff51afd7ed558ccd;
    h ^= h >> 33;
    h *%= 0xc4ceb9fe1a85ec53;
    return h ^ (h >> 33);
}

fn mix(word: u64) u64 {
    return std.math.rotl(u64, word *% c1, 31) *% c2;
}
