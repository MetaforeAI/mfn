//! Native layers do not implement HTTP/CORS; reject unsafe operational origins.
const std = @import("std");
pub fn validate(text: []const u8) !void {
    if (text.len == 0) return;
    var origins = std.mem.splitScalar(u8, text, ',');
    while (origins.next()) |item| try origin(std.mem.trim(u8, item, " \t\r\n"));
}

fn origin(value: []const u8) !void {
    for (value) |byte| if (byte < 33 or byte > 126 or byte == '*' or byte == '\\') return error.InvalidEnvironment;
    const parsed = std.Uri.parse(value) catch return error.InvalidEnvironment;
    if (!std.ascii.eqlIgnoreCase(parsed.scheme, "http") and !std.ascii.eqlIgnoreCase(parsed.scheme, "https")) return error.InvalidEnvironment;
    if (parsed.user != null or parsed.password != null or parsed.query != null or parsed.fragment != null) return error.InvalidEnvironment;
    const path = switch (parsed.path) {
        .raw, .percent_encoded => |bytes| bytes,
    };
    if (path.len != 0 and !std.mem.eql(u8, path, "/")) return error.InvalidEnvironment;
    const host = parsed.host orelse return error.InvalidEnvironment;
    var buffer: [256]u8 = undefined;
    try validateHost(host.toRaw(&buffer) catch return error.InvalidEnvironment);
}

fn validateHost(host: []const u8) !void {
    if (host.len == 0) return error.InvalidEnvironment;
    if (host[0] == '[') {
        if (host.len < 3 or host[host.len - 1] != ']') return error.InvalidEnvironment;
        var buffer: [256]u8 = undefined;
        const text = std.fmt.bufPrintZ(&buffer, "{s}", .{host[1 .. host.len - 1]}) catch return error.InvalidEnvironment;
        var address: [16]u8 = undefined;
        if (@import("../storage/io.zig").c.inet_pton(@import("../storage/io.zig").c.AF_INET6, text.ptr, &address) != 1) return error.InvalidEnvironment;
        return;
    }
    for (host) |byte| if (byte < 33 or byte > 126 or std.mem.indexOfScalar(u8, "%*#/:<>?@[\\]^|", byte) != null) return error.InvalidEnvironment;
}

test "native CORS validates real authority, port and fail-closed paths" {
    for ([_][]const u8{ "", "http://localhost:8080", "https://example.com/", "http://[::1]:80", "https://%65xample.com" }) |value| try validate(value);
    for ([_][]const u8{ "*", "http://:", "https://[a]/", "https://user@example.com", "http://x:65536", "https://x/path", "https://x?", "https://x/#", "https://x,", "https://%3a/", "https://x\\evil" }) |value| try std.testing.expectError(error.InvalidEnvironment, validate(value));
}
