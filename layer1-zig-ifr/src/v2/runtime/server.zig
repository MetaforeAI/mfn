const std = @import("std");
const io = @import("../storage/io.zig");
const c = io.c;
const time = @import("../../platform/time.zig");
const Slot = struct { fd: c_int = -1, thread: ?std.Thread = null, done: std.atomic.Value(bool) = .init(true) };
pub const Runtime = struct {
    engine: *@import("../owner/engine.zig").Engine,
    socket: @import("socket.zig").Socket,
    slots: [16]Slot = @splat(.{}),
    mutex: @import("../../platform/mutex.zig").Mutex = .{},
    stopping: std.atomic.Value(bool) = .init(false),
};
var signalled: std.atomic.Value(bool) = .init(false);
fn signalHandler(_: c_int) callconv(.c) void {
    signalled.store(true, .release);
}

pub fn serve(engine: *@import("../owner/engine.zig").Engine, runtime_path: []const u8) !void {
    var deadline: ?i128 = null;
    errdefer engine.shutdown(deadline orelse time.nanoTimestamp() + 30 * std.time.ns_per_s) catch {};
    const socket = try @import("socket.zig").Socket.open(runtime_path);
    var socket_live = true;
    defer if (socket_live) {
        socket.close() catch {};
    };
    const runtime = try engine.allocator.create(Runtime);
    runtime.* = .{ .engine = engine, .socket = socket };
    var releasable = true;
    defer if (releasable) {
        runtime.mutex.deinit();
        engine.allocator.destroy(runtime);
    };
    signalled.store(false, .release);
    const previous_term = c.signal(c.SIGTERM, signalHandler);
    if (previous_term == c.SIG_ERR) return error.SignalFailure;
    defer _ = c.signal(c.SIGTERM, previous_term);
    const previous_int = c.signal(c.SIGINT, signalHandler);
    if (previous_int == c.SIG_ERR) return error.SignalFailure;
    defer _ = c.signal(c.SIGINT, previous_int);
    releasable = false; // A timed-out connection retains every referenced allocation until process exit.
    const result = acceptLoop(runtime);
    deadline = time.nanoTimestamp() + 30 * std.time.ns_per_s;
    try @import("../owner/lifecycle.zig").closeAdmission(engine, deadline.?);
    try drain(runtime, deadline.?);
    releasable = true;
    socket_live = false;
    try socket.close();
    try engine.shutdown(deadline.?);
    try result;
}

fn healthy(runtime: *Runtime) bool {
    return !runtime.engine.journal.failed.load(.acquire) and !runtime.engine.journal.disk.failure.load(.acquire) and !runtime.engine.scheduler_failed.load(.acquire) and !runtime.engine.runtime_failed.load(.acquire);
}

fn acceptLoop(runtime: *Runtime) !void {
    while (!signalled.load(.acquire) and healthy(runtime)) {
        var poll: c.struct_pollfd = .{ .fd = runtime.socket.fd, .events = c.POLLIN, .revents = 0 };
        const count = c.poll(&poll, 1, 50);
        if (count < 0 and c.__errno_location().* != c.EINTR) return io.failure();
        if (count <= 0) continue;
        const fd = c.accept4(runtime.socket.fd, .{ .__sockaddr__ = null }, null, c.SOCK_NONBLOCK | c.SOCK_CLOEXEC);
        if (fd < 0) {
            if (c.__errno_location().* == c.EINTR or c.__errno_location().* == c.EAGAIN) continue;
            return io.failure();
        }
        accept(runtime, fd) catch |err| {
            _ = c.close(fd);
            return err;
        };
    }
    if (!healthy(runtime)) return error.OwnerFailure;
}

fn accept(runtime: *Runtime, fd: c_int) !void {
    var peer: c.struct_ucred = undefined;
    var length: c.socklen_t = @sizeOf(c.struct_ucred);
    if (c.getsockopt(fd, c.SOL_SOCKET, c.SO_PEERCRED, &peer, &length) != 0 or length != @sizeOf(c.struct_ucred) or peer.uid != c.geteuid()) {
        _ = runtime.engine.rejected_connections.fetchAdd(1, .monotonic);
        _ = c.close(fd);
        return;
    }
    for (&runtime.slots, 0..) |*slot, index| {
        if (!slot.done.load(.acquire)) continue;
        if (slot.thread) |thread| thread.join();
        slot.thread = null;
        runtime.mutex.lock();
        slot.fd = fd;
        runtime.mutex.unlock();
        slot.done.store(false, .release);
        slot.thread = std.Thread.spawn(.{}, @import("connection.zig").run, .{ runtime, index, fd }) catch |err| {
            slot.fd = -1;
            slot.done.store(true, .release);
            return err;
        };
        return;
    }
    _ = runtime.engine.rejected_connections.fetchAdd(1, .monotonic);
    _ = c.close(fd);
}

fn drain(runtime: *Runtime, deadline: i128) !void {
    runtime.stopping.store(true, .release);
    runtime.mutex.lock();
    for (runtime.slots) |slot| if (slot.fd >= 0) {
        _ = c.shutdown(slot.fd, c.SHUT_RD);
    };
    runtime.mutex.unlock();
    for (&runtime.slots) |*slot| {
        while (!slot.done.load(.acquire)) {
            try time.check(deadline);
            time.sleep(100_000);
        }
        if (slot.thread) |thread| thread.join();
        slot.thread = null;
    }
}
