//! A bounded raw DEFLATE (RFC 1951) decoder for layer 1's stored content. Every read of the input
//! and every write of the output is checked; malformed, truncated or oversized streams fail with
//! `CorruptStorage`. Zig 0.16's `std.compress.flate.Decompress` is not used to read stored bytes:
//! on a stream that ends inside a Huffman code its end-of-input check (`tossBitsShort`) lets
//! `Reader.toss` run past the buffer, which is an assertion panic in a ReleaseSafe build.
const std = @import("std");
const Corrupt = error{CorruptStorage};
const max_bits = 15;
const length_base = [29]u16{ 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258 };
const length_extra = [29]u5{ 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0 };
const distance_base = [30]u16{ 1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577 };
const distance_extra = [30]u5{ 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13 };
const length_order = [19]u8{ 16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15 };

/// Input bits, least significant first, one byte loaded at a time.
const Bits = struct {
    input: []const u8,
    position: usize = 0,
    buffer: u32 = 0,
    count: u5 = 0,

    fn take(self: *Bits, need: u5) Corrupt!u32 {
        var value: u32 = self.buffer;
        var have: u6 = self.count;
        while (have < need) : (have += 8) {
            if (self.position == self.input.len) return error.CorruptStorage;
            value |= @as(u32, self.input[self.position]) << @intCast(have);
            self.position += 1;
        }
        const mask: u32 = (@as(u32, 1) << need) - 1;
        self.buffer = value >> need;
        self.count = @intCast(have - need);
        return value & mask;
    }

    fn alignByte(self: *Bits) void {
        self.buffer = 0;
        self.count = 0;
    }
};

/// A canonical Huffman code: how many codes of each length, and the symbols in code order.
fn Huffman(comptime symbols: usize) type {
    return struct {
        count: [max_bits + 1]u16 = @splat(0),
        symbol: [symbols]u16 = @splat(0),

        /// Over-subscribed lengths are corrupt; an incomplete code decodes until it meets an unused code.
        fn build(self: *@This(), lengths: []const u4) Corrupt!void {
            for (lengths) |length| self.count[length] += 1;
            var left: i32 = 1;
            for (1..max_bits + 1) |length| {
                left = left * 2 - self.count[length];
                if (left < 0) return error.CorruptStorage;
            }
            var offsets: [max_bits + 1]u16 = @splat(0);
            for (1..max_bits) |length| offsets[length + 1] = offsets[length] + self.count[length];
            for (lengths, 0..) |length, value| {
                if (length == 0) continue;
                self.symbol[offsets[length]] = @intCast(value);
                offsets[length] += 1;
            }
        }

        fn decode(self: *const @This(), bits: *Bits) Corrupt!u16 {
            var code: i32 = 0;
            var first: i32 = 0;
            var index: i32 = 0;
            for (1..max_bits + 1) |length| {
                code |= @intCast(try bits.take(1));
                const count: i32 = self.count[length];
                if (code - first < count) return self.symbol[@intCast(index + code - first)];
                index += count;
                first = (first + count) << 1;
                code <<= 1;
            }
            return error.CorruptStorage;
        }
    };
}
const Literals = Huffman(288);
const Distances = Huffman(30);

/// Output of exactly the stated length: a write past it is corrupt, never an over-write.
const Output = struct {
    bytes: []u8,
    written: usize = 0,

    fn literal(self: *Output, byte: u8) Corrupt!void {
        if (self.written == self.bytes.len) return error.CorruptStorage;
        self.bytes[self.written] = byte;
        self.written += 1;
    }

    fn copy(self: *Output, distance: usize, length: usize) Corrupt!void {
        if (distance == 0 or distance > self.written or length > self.bytes.len - self.written) return error.CorruptStorage;
        for (0..length) |_| {
            self.bytes[self.written] = self.bytes[self.written - distance];
            self.written += 1;
        }
    }
};

/// Decodes the whole stream into `output`; it must fill `output` exactly and end exactly at the end of `input`.
pub fn decode(input: []const u8, output: []u8) Corrupt!void {
    var bits: Bits = .{ .input = input };
    var out: Output = .{ .bytes = output };
    while (true) {
        const final = try bits.take(1) == 1;
        switch (try bits.take(2)) {
            0 => try stored(&bits, &out),
            1 => try fixed(&bits, &out),
            2 => try dynamic(&bits, &out),
            else => return error.CorruptStorage,
        }
        if (final) break;
    }
    if (out.written != output.len or bits.position != input.len) return error.CorruptStorage;
}

fn stored(bits: *Bits, out: *Output) Corrupt!void {
    bits.alignByte();
    const length = try bits.take(16);
    if (length != ~try bits.take(16) & 0xffff) return error.CorruptStorage;
    if (length > bits.input.len - bits.position or length > out.bytes.len - out.written) return error.CorruptStorage;
    @memcpy(out.bytes[out.written..][0..length], bits.input[bits.position..][0..length]);
    out.written += length;
    bits.position += length;
}

fn fixed(bits: *Bits, out: *Output) Corrupt!void {
    var lengths: [288]u4 = undefined;
    for (&lengths, 0..) |*length, symbol| length.* = fixedLength(symbol);
    var literals: Literals = .{};
    try literals.build(&lengths);
    const five: [30]u4 = @splat(5);
    var distances: Distances = .{};
    try distances.build(&five);
    try codes(bits, out, &literals, &distances);
}

/// The fixed literal/length code of RFC 1951 section 3.2.6.
fn fixedLength(symbol: usize) u4 {
    return switch (symbol) {
        0...143 => 8,
        144...255 => 9,
        256...279 => 7,
        else => 8,
    };
}

fn dynamic(bits: *Bits, out: *Output) Corrupt!void {
    const literal_count = try bits.take(5) + 257;
    const distance_count = try bits.take(5) + 1;
    const length_count = try bits.take(4) + 4;
    if (literal_count > 286 or distance_count > 30) return error.CorruptStorage;
    var code_lengths: [19]u4 = @splat(0);
    for (length_order[0..length_count]) |symbol| code_lengths[symbol] = @intCast(try bits.take(3));
    var lengths_code: Huffman(19) = .{};
    try lengths_code.build(&code_lengths);
    var lengths: [286 + 30]u4 = @splat(0);
    const total = literal_count + distance_count;
    try readLengths(bits, &lengths_code, lengths[0..total]);
    if (lengths[256] == 0) return error.CorruptStorage;
    var literals: Literals = .{};
    try literals.build(lengths[0..literal_count]);
    var distances: Distances = .{};
    try distances.build(lengths[literal_count..total]);
    try codes(bits, out, &literals, &distances);
}

fn readLengths(bits: *Bits, code: *const Huffman(19), lengths: []u4) Corrupt!void {
    var index: usize = 0;
    while (index < lengths.len) {
        const symbol = try code.decode(bits);
        if (symbol < 16) {
            lengths[index] = @intCast(symbol);
            index += 1;
            continue;
        }
        const repeat: Repeat = switch (symbol) {
            16 => .{ .value = if (index == 0) return error.CorruptStorage else lengths[index - 1], .count = 3 + try bits.take(2) },
            17 => .{ .value = 0, .count = 3 + try bits.take(3) },
            else => .{ .value = 0, .count = 11 + try bits.take(7) },
        };
        if (repeat.count > lengths.len - index) return error.CorruptStorage;
        @memset(lengths[index..][0..repeat.count], repeat.value);
        index += repeat.count;
    }
}
const Repeat = struct { value: u4, count: u32 };

fn codes(bits: *Bits, out: *Output, literals: *const Literals, distances: *const Distances) Corrupt!void {
    while (true) {
        const symbol = try literals.decode(bits);
        if (symbol < 256) {
            try out.literal(@intCast(symbol));
            continue;
        }
        if (symbol == 256) return;
        const index = symbol - 257;
        if (index >= length_base.len) return error.CorruptStorage;
        const length = length_base[index] + try bits.take(length_extra[index]);
        const code = try distances.decode(bits);
        if (code >= distance_base.len) return error.CorruptStorage;
        const distance = distance_base[code] + try bits.take(distance_extra[code]);
        try out.copy(distance, length);
    }
}
