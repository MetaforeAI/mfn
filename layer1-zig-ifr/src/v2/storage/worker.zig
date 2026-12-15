const std = @import("std");
const j = @import("journal.zig");
const io = @import("io.zig");
const time = @import("../../platform/time.zig");
const Batch = struct { items: [128]j.Queued = undefined, count: usize = 0, bytes: usize = 0 };

pub fn start(self: *j.Journal) !void {
    self.thread = try std.Thread.spawn(.{}, run, .{self});
}

fn take(self: *j.Journal) Batch {
    self.mutex.lock();
    defer self.mutex.unlock();
    var batch: Batch = .{};
    while (self.count > 0 and batch.count < batch.items.len) {
        const queued = self.queue[self.head].?;
        if (batch.count > 0 and queued.frame.len > 1024 * 1024 -| batch.bytes) break;
        batch.items[batch.count] = queued;
        batch.count += 1;
        batch.bytes += queued.frame.len;
        self.queue[self.head] = null;
        self.head = (self.head + 1) % self.queue.len;
        self.count -= 1;
    }
    return batch;
}

fn write(self: *j.Journal, batch: *const Batch) !void {
    self.disk_mutex.lock();
    defer self.disk_mutex.unlock();
    if (self.disk.failure.load(.acquire)) return error.WriterFailed;
    for (batch.items[0..batch.count]) |queued| try io.writeAll(self.disk.wal, queued.frame);
    const sequence = batch.items[batch.count - 1].sequence;
    const marker = try @import("wal.zig").encode(self.allocator, @import("wal.zig").Commit{ .sequence = sequence, .count = batch.count }, &.{});
    defer self.allocator.free(marker);
    try io.writeAll(self.disk.wal, marker);
    try io.syncFd(self.disk.wal);
    self.disk.sequence = sequence;
    _ = self.disk.unsnapshotted_bytes.fetchAdd(batch.bytes + marker.len, .release);
    self.committed.store(sequence, .release);
    if ((try io.stat(self.disk.wal)).st_size >= 64 * 1024 * 1024) try self.disk.seal();
}

fn release(self: *j.Journal, batch: *const Batch) void {
    for (batch.items[0..batch.count]) |queued| self.allocator.free(queued.frame);
    self.mutex.lock();
    defer self.mutex.unlock();
    self.bytes -= batch.bytes;
    self.events -= batch.count;
}

fn run(self: *j.Journal) void {
    defer self.done.store(true, .release);
    while (true) {
        if (self.disk.failure.load(.acquire)) {
            self.failed.store(true, .release);
            discard(self);
            return;
        }
        if (!self.closing.load(.acquire)) time.sleep(5 * std.time.ns_per_ms);
        const batch = take(self);
        if (batch.count == 0) {
            if (self.closing.load(.acquire)) return;
            continue;
        }
        write(self, &batch) catch {
            self.failed.store(true, .release);
            self.disk.failure.store(true, .release);
            release(self, &batch);
            discard(self);
            return;
        };
        release(self, &batch);
    }
}

fn discard(self: *j.Journal) void {
    while (true) {
        const batch = take(self);
        if (batch.count == 0) return;
        release(self, &batch);
    }
}
