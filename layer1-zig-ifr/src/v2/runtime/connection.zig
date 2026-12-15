const std = @import("std");
const io = @import("../storage/io.zig");
const c = io.c;
const time = @import("../../platform/time.zig");
const Runtime = @import("server.zig").Runtime;

pub fn run(runtime: *Runtime, index: usize, fd: c_int) void {
    defer {
        runtime.mutex.lock();
        runtime.slots[index].fd = -1;
        _ = c.close(fd);
        runtime.mutex.unlock();
        runtime.slots[index].done.store(true, .release);
    }
    serve(runtime, fd) catch |err| {
        if (err == error.OutOfMemory) {
            _ = runtime.engine.internal_failures.fetchAdd(1, .monotonic);
            runtime.engine.runtime_failed.store(true, .release);
        } else _ = runtime.engine.peer_failures.fetchAdd(1, .monotonic);
    };
}

fn serve(runtime: *Runtime, fd: c_int) !void {
    var decoder: @import("../protocol/frame.zig").Decoder = .{ .allocator = runtime.engine.allocator };
    defer decoder.deinit();
    var idle = time.nanoTimestamp() + 5 * std.time.ns_per_s;
    var buffer: [64 * 1024]u8 = undefined;
    while (!runtime.stopping.load(.acquire)) {
        const limit = if (decoder.started_ns) |first| first + 5 * std.time.ns_per_s else idle;
        try readable(fd, limit, runtime);
        const count = c.recv(fd, &buffer, buffer.len, 0);
        if (count == 0) return;
        if (count < 0) {
            if (c.__errno_location().* == c.EAGAIN or c.__errno_location().* == c.EINTR) continue;
            return error.PeerClosed;
        }
        const received = time.nanoTimestamp();
        var offset: usize = 0;
        const size: usize = @intCast(count);
        while (offset < size) {
            if (runtime.stopping.load(.acquire)) return;
            const progress = try decoder.push(buffer[offset..size], received, time.nanoTimestamp());
            offset += progress.consumed;
            if (progress.frame) |frame| {
                defer runtime.engine.allocator.free(frame.bytes);
                try handle(runtime, fd, frame);
                idle = time.nanoTimestamp() + 5 * std.time.ns_per_s;
            }
        }
    }
}

fn handle(runtime: *Runtime, fd: c_int, frame: @import("../protocol/frame.zig").Frame) !void {
    const reply = try runtime.engine.execute(runtime.engine.allocator, frame.bytes, frame.first_byte_ns);
    defer runtime.engine.allocator.free(reply.bytes);
    var header: [4]u8 = undefined;
    std.mem.writeInt(u32, &header, @intCast(reply.bytes.len), .little);
    try @import("transport.zig").send(fd, &header, reply.deadline);
    try @import("transport.zig").send(fd, reply.bytes, reply.deadline);
}

fn readable(fd: c_int, deadline: i128, runtime: *Runtime) !void {
    while (!runtime.stopping.load(.acquire)) {
        try time.check(deadline);
        var poll: c.struct_pollfd = .{ .fd = fd, .events = c.POLLIN, .revents = 0 };
        const result = c.poll(&poll, 1, 50);
        if (result > 0) return;
        if (result < 0 and c.__errno_location().* != c.EINTR) return error.PeerClosed;
    }
    return error.Closed;
}
