const std = @import("std");
const c = @import("c.zig").c;

/// Linux PTHREAD_MUTEX_INITIALIZER is the zero-initialized default mutex.
pub const Mutex = struct {
    inner: c.pthread_mutex_t = std.mem.zeroes(c.pthread_mutex_t),
    pub const lock = acquire;
    pub const unlock = release;
    pub const lockUntil = acquireUntil;
    pub const tryLock = tryAcquire;
    pub const deinit = destroy;
};

fn acquire(self: *Mutex) void {
    std.debug.assert(c.pthread_mutex_lock(&self.inner) == 0);
}

fn release(self: *Mutex) void {
    std.debug.assert(c.pthread_mutex_unlock(&self.inner) == 0);
}

fn tryAcquire(self: *Mutex) bool {
    const result = c.pthread_mutex_trylock(&self.inner);
    std.debug.assert(result == 0 or result == c.EBUSY);
    return result == 0;
}

fn acquireUntil(self: *Mutex, deadline_ns: i128) !void {
    while (@import("time.zig").nanoTimestamp() < deadline_ns) {
        const result = c.pthread_mutex_trylock(&self.inner);
        if (result == 0) {
            if (@import("time.zig").nanoTimestamp() < deadline_ns) return;
            release(self);
            return error.Deadline;
        }
        if (result != c.EBUSY) return error.MutexFailure;
        @import("time.zig").sleep(100_000);
    }
    return error.Deadline;
}

fn destroy(self: *Mutex) void {
    std.debug.assert(c.pthread_mutex_destroy(&self.inner) == 0);
}
