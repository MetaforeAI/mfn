const std = @import("std");
const io = @import("../storage/io.zig");
const c = io.c;
pub const Config = struct { data: []const u8, runtime: []const u8, token: []const u8 };
const allowed = [_][]const u8{ "MFN_DATA_DIR", "MFN_RUNTIME_DIR", "MFN_AUTH_TOKEN_FILE", "MFN_API_BIND", "MFN_API_PORT", "MFN_CORS_ORIGINS", "MFN_CONTAINER_NETWORK", "MFN_CONTROL_CHECKPOINT_DEADLINE_SECONDS" };

fn env(name: [:0]const u8) ?[]const u8 {
    const pointer = c.getenv(name.ptr) orelse return null;
    return std.mem.span(pointer);
}

pub fn load() !Config {
    var index: usize = 0;
    while (c.environ[index]) |entry| : (index += 1) {
        const value = std.mem.span(entry);
        const split = std.mem.indexOfScalar(u8, value, '=') orelse continue;
        const key = value[0..split];
        if (std.mem.startsWith(u8, key, "MFN_")) {
            if (!known(key)) return error.UnsupportedEnvironment;
            if (!std.unicode.utf8ValidateSlice(value[split + 1 ..])) return error.InvalidEnvironment;
        }
    }
    const result: Config = .{ .data = env("MFN_DATA_DIR") orelse return error.MissingEnvironment, .runtime = env("MFN_RUNTIME_DIR") orelse return error.MissingEnvironment, .token = env("MFN_AUTH_TOKEN_FILE") orelse return error.MissingEnvironment };
    const port = try std.fmt.parseInt(u16, env("MFN_API_PORT") orelse "8080", 10);
    if (port == 0) return error.InvalidEnvironment;
    try validateBind(env("MFN_API_BIND") orelse "127.0.0.1", env("MFN_CONTAINER_NETWORK") orelse "false");
    try @import("cors.zig").validate(env("MFN_CORS_ORIGINS") orelse "");
    try token(result.token);
    return result;
}

fn known(name: []const u8) bool {
    for (allowed) |key| if (std.mem.eql(u8, name, key)) return true;
    return false;
}

fn validateBind(value: []const u8, container: []const u8) !void {
    if (!std.mem.eql(u8, container, "true") and !std.mem.eql(u8, container, "false")) return error.InvalidEnvironment;
    var name: [128]u8 = undefined;
    const text = try std.fmt.bufPrintZ(&name, "{s}", .{value});
    var bytes: [16]u8 = @splat(0);
    if (c.inet_pton(c.AF_INET, text.ptr, &bytes) == 1) {
        if (bytes[0] == 127) return;
        if (std.mem.eql(u8, container, "true") and std.mem.allEqual(u8, bytes[0..4], 0)) return;
    } else if (c.inet_pton(c.AF_INET6, text.ptr, &bytes) == 1) {
        if (std.mem.allEqual(u8, bytes[0..15], 0) and bytes[15] == 1) return;
        if (std.mem.eql(u8, container, "true") and std.mem.allEqual(u8, &bytes, 0)) return;
    }
    return error.InvalidEnvironment;
}

fn token(path: []const u8) !void {
    if (path.len == 0 or path[0] != '/' or path.len > 4096) return error.InvalidEnvironment;
    const slash = std.mem.lastIndexOfScalar(u8, path, '/').?;
    const parent = try io.Dir.open(if (slash == 0) "/" else path[0..slash]);
    defer parent.close();
    const name = path[slash + 1 ..];
    if (name.len == 0 or name.len > 255 or std.mem.indexOfScalar(u8, name, 0) != null) return error.InvalidToken;
    var buffer: [256]u8 = undefined;
    const z = try std.fmt.bufPrintZ(&buffer, "{s}", .{name});
    const fd = c.openat(parent.fd, z.ptr, c.O_RDONLY | c.O_NONBLOCK | c.O_CLOEXEC | c.O_NOFOLLOW);
    if (fd < 0) return io.failure();
    defer _ = c.close(fd);
    try io.regular(fd);
    if ((try io.stat(fd)).st_size > 4097) return error.InvalidToken;
    var bytes: [4097]u8 = undefined;
    var count = try io.readAt(fd, &bytes, 0);
    if (count > 0 and bytes[count - 1] == '\n') count -= 1;
    if (count < 32 or count > 4096) return error.InvalidToken;
    for (bytes[0..count]) |byte| if (byte < 33 or byte > 126) return error.InvalidToken;
}
