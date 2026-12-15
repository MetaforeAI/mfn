//! Migrated v2 native probe. No legacy messages or fabricated benchmark success.
const std = @import("std");
const c = @import("platform/c.zig").c;
const io = @import("v2/storage/io.zig");
const transport = @import("v2/runtime/transport.zig");
const time = @import("platform/time.zig");

pub fn main() !void {
    const root = c.getenv("MFN_RUNTIME_DIR") orelse return error.MissingEnvironment;
    var address: c.struct_sockaddr_un = std.mem.zeroes(c.struct_sockaddr_un);
    address.sun_family = c.AF_UNIX;
    _ = try std.fmt.bufPrintZ(&address.sun_path, "{s}/layer1.sock", .{std.mem.span(root)});
    const fd = c.socket(c.AF_UNIX, c.SOCK_STREAM | c.SOCK_CLOEXEC | c.SOCK_NONBLOCK, 0);
    if (fd < 0) return io.failure();
    defer _ = c.close(fd);
    const deadline = time.nanoTimestamp() + 5 * std.time.ns_per_s;
    if (c.connect(fd, .{ .__sockaddr_un__ = &address }, @sizeOf(c.struct_sockaddr_un)) != 0 and c.__errno_location().* != c.EINPROGRESS) return io.failure();
    try transport.wait(fd, c.POLLOUT, deadline);
    var connection_error: c_int = 0;
    var size: c.socklen_t = @sizeOf(c_int);
    if (c.getsockopt(fd, c.SOL_SOCKET, c.SO_ERROR, &connection_error, &size) != 0 or connection_error != 0) return error.ConnectionFailed;
    const body = "{\"version\":2,\"request_id\":\"ifr-client-probe\",\"operation\":\"health.get\",\"payload\":{}}";
    const framed = try @import("v2/protocol/frame.zig").encode(std.heap.c_allocator, body);
    defer std.heap.c_allocator.free(framed);
    try transport.send(fd, framed, deadline);
    var header: [4]u8 = undefined;
    try transport.receive(fd, &header, deadline);
    const length = std.mem.readInt(u32, &header, .little);
    if (length == 0 or length > 10 * 1024 * 1024) return error.InvalidFrame;
    const response = try std.heap.c_allocator.alloc(u8, length);
    defer std.heap.c_allocator.free(response);
    try transport.receive(fd, response, deadline);
    const parsed = try @import("v2/protocol/json.zig").parse(std.heap.c_allocator, response);
    defer parsed.deinit();
    const typed = try @import("v2/protocol/json.zig").typed(@import("v2/protocol/response.zig").Response, parsed.arena.allocator(), parsed.value);
    try typed.validateFor("ifr-client-probe");
    if (typed.status != .ok) return error.Unhealthy;
    std.debug.print("{s}\n", .{response});
}
