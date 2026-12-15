const std = @import("std");
const record = @import("record.zig");

pub fn poolId(text: []const u8) !void {
    if (text.len == 0 or text.len > 64) return error.InvalidPool;
    for (text, 0..) |byte, index| {
        if (std.ascii.isLower(byte) or std.ascii.isDigit(byte)) continue;
        if (index == 0 or (byte != '_' and byte != '-')) return error.InvalidPool;
    }
}

pub fn identifier(text: []const u8) !void {
    if (text.len == 0 or text.len > 128 or !std.unicode.utf8ValidateSlice(text)) return error.InvalidIdentifier;
    var view = std.unicode.Utf8View.initUnchecked(text).iterator();
    while (view.nextCodepoint()) |point| {
        if (point <= 31 or (point >= 127 and point <= 159)) return error.InvalidIdentifier;
    }
}

pub fn requestId(text: []const u8) !void {
    if (text.len == 0 or text.len > 128) return error.InvalidIdentifier;
    for (text) |byte| {
        if (!std.ascii.isAlphanumeric(byte) and byte != '-' and byte != '_') return error.InvalidIdentifier;
    }
}

pub fn tags(items: []const []const u8) !void {
    if (items.len > 128) return error.InvalidCollection;
    for (items) |item| if (item.len > 128) return error.InvalidCollection;
}

pub fn metadata(items: std.json.ArrayHashMap([]const u8)) !void {
    if (items.map.count() > 128) return error.InvalidCollection;
    for (items.map.keys(), items.map.values()) |key, value| {
        if (key.len > 128 or value.len > 8192) return error.InvalidCollection;
    }
}

pub fn retention(value: record.Retention) !void {
    if (value.pinned and value.expires_at_us != null) return error.InvalidRetention;
}

pub fn topK(count: usize) !void {
    if (count == 0 or count > 100) return error.InvalidLimit;
}

pub fn operationAt(id: []const u8, now_us: u64) !void {
    try record.uuid(id, true);
    var digits: [12]u8 = undefined;
    @memcpy(digits[0..8], id[0..8]);
    @memcpy(digits[8..12], id[9..13]);
    const issued = try std.fmt.parseInt(u64, &digits, 16) * 1000;
    if (issued > now_us and issued - now_us > 300_000_000) return error.FutureOperation;
    if (now_us > issued and now_us - issued > 604_800_000_000) return error.ExpiredOperation;
}
