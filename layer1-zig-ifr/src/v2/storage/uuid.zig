const std = @import("std");
const c = @import("../../platform/c.zig").c;
pub const Uuid = [16]u8;

pub fn parse(input: []const u8, is_operation: bool) !Uuid {
    try @import("../record.zig").uuid(input, is_operation);
    var compact: [32]u8 = undefined;
    var index: usize = 0;
    for (input) |byte| {
        if (byte == '-') continue;
        compact[index] = byte;
        index += 1;
    }
    var bytes: Uuid = undefined;
    _ = try std.fmt.hexToBytes(&bytes, &compact);
    return bytes;
}

pub fn text(bytes: Uuid) [36]u8 {
    const hex = std.fmt.bytesToHex(bytes, .lower);
    var result: [36]u8 = undefined;
    _ = std.fmt.bufPrint(&result, "{s}-{s}-{s}-{s}-{s}", .{ hex[0..8], hex[8..12], hex[12..16], hex[16..20], hex[20..] }) catch unreachable;
    return result;
}

pub fn random() !Uuid {
    var bytes: Uuid = undefined;
    var offset: usize = 0;
    while (offset < bytes.len) {
        const count = c.getrandom(bytes[offset..].ptr, bytes.len - offset, 0);
        if (count < 0) {
            if (c.__errno_location().* == c.EINTR) continue;
            return error.RandomFailure;
        }
        if (count == 0) return error.RandomFailure;
        offset += @intCast(count);
    }
    bytes[6] = (bytes[6] & 15) | 0x40;
    bytes[8] = (bytes[8] & 63) | 0x80;
    return bytes;
}

pub fn issued(id: Uuid) u64 {
    return std.mem.readInt(u48, id[0..6], .big) * @as(u64, 1000);
}

pub fn operation() !Uuid {
    var id = try random();
    std.mem.writeInt(u48, id[0..6], @intCast(@import("../../platform/time.zig").micros() / 1000), .big);
    id[6] = (id[6] & 15) | 0x70;
    return id;
}

pub fn validateAt(id: Uuid, now_us: u64) !void {
    const when = issued(id);
    if (id[6] >> 4 != 7 or id[8] >> 6 != 2) return error.InvalidOperationId;
    if (when > now_us and when - now_us > 300_000_000) return error.FutureOperation;
    if (now_us > when and now_us - when > 604_800_000_000) return error.ExpiredOperation;
}
