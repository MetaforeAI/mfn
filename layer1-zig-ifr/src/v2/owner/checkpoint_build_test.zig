//! A checkpoint while it builds: what the owner still answers, how closing cancels it,
//! and what a failed unpublished build leaves. Real files, real LMDB, no fake backend.
const std = @import("std");
const t = std.testing;
const s = @import("test_support.zig");
const Engine = @import("engine.zig").Engine;
const time = @import("../../platform/time.zig");
const directory = @import("../storage/directory.zig");
const lease_id = "20000000-abcd-4000-8000-000000000001";
/// An empty payload object (`.{}` would encode as an empty array).
const Empty = struct {};

/// Pool "a" and `count` committed memories of `size` random letters each (stored compressed, a little over half).
fn load(owner: *Engine, count: usize, size: usize) !void {
    const create = try s.request("pool.put", "a", .{ .vector_space = s.storage_space, .capacity = @as(usize, 1000) }, &try s.id(), false);
    defer t.allocator.free(create);
    try s.committed(owner, create);
    const content = try t.allocator.alloc(u8, size);
    defer t.allocator.free(content);
    var prng = std.Random.DefaultPrng.init(11);
    for (1..count + 1) |number| {
        for (content) |*byte| byte.* = 'a' + prng.random().uintLessThan(u8, 26);
        var buffer: [20]u8 = undefined;
        const put = try s.request("memory.put", "a", .{ .memory_id = try std.fmt.bufPrint(&buffer, "{d}", .{number}), .embedding = s.storage_embedding, .content = content }, &try s.id(), false);
        defer t.allocator.free(put);
        try s.committed(owner, put);
    }
}

/// An admin request with a 30 s deadline; caller frees.
fn admin(operation: []const u8, payload: anytype) ![]u8 {
    return @import("../protocol/output.zig").encode(t.allocator, .{ .version = @as(u8, 2), .request_id = "test", .operation = operation, .timeout_ms = @as(u64, 30_000), .payload = payload }, 4096);
}

/// `admin.snapshot` on its own thread, as a peer sends it.
const Snapshot = struct {
    owner: *Engine,
    status: [16]u8 = @splat(0),
    code: [16]u8 = @splat(0),
    elapsed_ns: i128 = 0,
    done: std.atomic.Value(bool) = .init(false),
    thread: ?std.Thread = null,

    fn start(self: *Snapshot) !void {
        self.thread = try std.Thread.spawn(.{}, run, .{self});
    }

    fn join(self: *Snapshot) void {
        if (self.thread) |thread| thread.join();
        self.thread = null;
    }

    fn run(self: *Snapshot) void {
        const started = time.nanoTimestamp();
        defer self.done.store(true, .release);
        defer self.elapsed_ns = time.nanoTimestamp() - started;
        const body = admin("admin.snapshot", Empty{}) catch return;
        defer t.allocator.free(body);
        const reply = s.call(self.owner, body) catch return;
        defer reply.deinit();
        const status = reply.value.object.get("status").?.string;
        @memcpy(self.status[0..@min(status.len, 16)], status[0..@min(status.len, 16)]);
        const failure = reply.value.object.get("error") orelse return;
        const code = failure.object.get("code").?.string;
        @memcpy(self.code[0..@min(code.len, 16)], code[0..@min(code.len, 16)]);
    }
};

/// Names in the layer 1 directory that are checkpoint files (`checkpoint-<uuid>.mdb` and its `-lock`).
fn checkpointFiles(owner: *Engine) !usize {
    const names = try directory.names(t.allocator, owner.journal.disk.dir, 8192);
    defer t.allocator.free(names);
    defer directory.freeNames(t.allocator, names);
    var count: usize = 0;
    for (names) |name| {
        if (std.mem.startsWith(u8, name, "checkpoint-")) count += 1;
    }
    return count;
}

/// Waits until the first checkpoint's unpublished candidate exists: the build is under way.
fn building(owner: *Engine, snapshot: *const Snapshot) !void {
    const deadline = time.nanoTimestamp() + 20 * std.time.ns_per_s;
    while (try checkpointFiles(owner) == 0) {
        if (snapshot.done.load(.acquire)) {
            std.debug.print("admin.snapshot ended before a candidate was seen: {s} {s}\n", .{ std.mem.sliceTo(&snapshot.status, 0), std.mem.sliceTo(&snapshot.code, 0) });
            return error.TestUnexpectedResult;
        }
        try time.check(deadline);
        time.sleep(100_000);
    }
    try t.expect(owner.journal.disk.root.value.body.snapshot == null);
}

/// Sends `body` and expects status `ok`, answered while the checkpoint is still in flight.
fn answeredDuring(owner: *Engine, body: []const u8) !void {
    const reply = try s.call(owner, body);
    defer reply.deinit();
    try t.expectEqualStrings("ok", reply.value.object.get("status").?.string);
    try t.expect(owner.snapshot_requests.load(.acquire) == 1);
}

test "flush, pause, resume and pin answer while a checkpoint builds; the pinned checkpoint stays complete" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    var stopped = false;
    defer if (!stopped) s.stop(owner);
    try load(owner, 24, 4 * 1024 * 1024);
    var snapshot: Snapshot = .{ .owner = owner };
    try snapshot.start();
    defer snapshot.join();
    try building(owner, &snapshot);
    for ([_][]const u8{ "admin.flush", "admin.pause_writes", "admin.resume_writes" }) |operation| {
        const body = try admin(operation, Empty{});
        defer t.allocator.free(body);
        try answeredDuring(owner, body);
    }
    const pin = try admin("admin.checkpoint.pin", .{ .lease_id = lease_id });
    defer t.allocator.free(pin);
    try answeredDuring(owner, pin);
    snapshot.join();
    try t.expectEqualStrings("ok", std.mem.sliceTo(&snapshot.status, 0));
    try t.expect(owner.journal.disk.root.value.body.snapshot != null);
    s.stop(owner);
    stopped = true;
    try pinnedComplete(&root, 25);
}

const Counter = struct {
    events: usize = 0,
    pub fn event(self: *Counter, _: @import("../storage/wal.zig").Event, _: []const u8) !void {
        self.events += 1;
    }
};

/// The lease still names files that verify and replay every event through its boundary.
fn pinnedComplete(root: *s.Root, events: usize) !void {
    const reopened = try Engine.open(t.allocator, root.path); // Recovery verifies every lease's files.
    defer s.stop(reopened);
    const pins = try reopened.journal.disk.dir.child("pins");
    defer pins.close();
    const lease = try @import("../storage/pins.zig").read(t.allocator, pins, lease_id ++ ".json");
    defer lease.deinit();
    try t.expectEqual(events, lease.value.boundary.sequence);
    const source = try @import("../storage/view.zig").View.open(t.allocator, reopened.journal.disk.dir, lease.value.manifest.body);
    defer source.close();
    var counter: Counter = .{};
    _ = try source.replay(false, &counter);
    try t.expectEqual(events, counter.events);
}

test "closing the owner cancels a checkpoint in progress, removes its candidate and publishes nothing" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    try load(owner, 24, 4 * 1024 * 1024);
    var snapshot: Snapshot = .{ .owner = owner };
    try snapshot.start();
    defer snapshot.join();
    try building(owner, &snapshot);
    const started = time.nanoTimestamp();
    try owner.shutdown(started + 2 * std.time.ns_per_s);
    const elapsed = time.nanoTimestamp() - started;
    snapshot.join();
    try t.expectEqualStrings("error", std.mem.sliceTo(&snapshot.status, 0));
    try t.expectEqualStrings("unavailable", std.mem.sliceTo(&snapshot.code, 0));
    try t.expect(owner.journal.disk.root.value.body.snapshot == null);
    try t.expectEqual(0, try checkpointFiles(owner));
    try t.expect(elapsed < std.time.ns_per_s);
    try owner.destroy();
    const reopened = try Engine.open(t.allocator, root.path);
    defer s.stop(reopened);
    try t.expectEqual(24, (try reopened.registry.stats(time.nanoTimestamp() + std.time.ns_per_s)).records);
    try t.expect(reopened.journal.disk.root.value.body.snapshot == null);
}

/// Ignores SIGXFSZ and limits every file this process writes to `bytes`; returns what to restore.
const FileLimit = struct {
    limit: std.posix.rlimit,
    action: std.posix.Sigaction,

    fn set(bytes: u64) !FileLimit {
        var saved: FileLimit = .{ .limit = try std.posix.getrlimit(.FSIZE), .action = undefined };
        const ignore: std.posix.Sigaction = .{ .handler = .{ .handler = std.posix.SIG.IGN }, .mask = std.posix.sigemptyset(), .flags = 0 };
        std.posix.sigaction(.XFSZ, &ignore, &saved.action);
        try std.posix.setrlimit(.FSIZE, .{ .cur = bytes, .max = saved.limit.max });
        return saved;
    }

    fn restore(self: *const FileLimit) void {
        std.posix.setrlimit(.FSIZE, self.limit) catch @panic("could not restore the file size limit");
        std.posix.sigaction(.XFSZ, &self.action, null);
    }
};

test "a scheduled checkpoint whose unpublished candidate cannot be written does not fence the writer" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    try load(owner, 4, 4 * 1024 * 1024);
    const first = try @import("../storage/checkpoint.zig").reconstruct(owner.journal, owner.root, .until_deadline, time.nanoTimestamp() + 30 * std.time.ns_per_s);
    first.deinit();
    const failures = owner.snapshot_failures.load(.acquire);
    {
        // The next candidate copies about 10 MB; the journal and manifests written meanwhile stay far smaller.
        const limit = try FileLimit.set(4 * 1024 * 1024);
        defer limit.restore();
        owner.journal.disk.unsnapshotted_bytes.store(256 * 1024 * 1024, .release);
        const deadline = time.nanoTimestamp() + 20 * std.time.ns_per_s;
        while (owner.snapshot_failures.load(.acquire) == failures) {
            try time.check(deadline);
            time.sleep(100_000);
        }
    }
    try t.expect(!owner.scheduler_failed.load(.acquire));
    try t.expect(!owner.journal.disk.failure.load(.acquire));
    try t.expect(owner.snapshot_failed.load(.acquire));
    try t.expectEqual(1, try checkpointFiles(owner)); // The published checkpoint only; the candidate was removed.
    const put = try s.request("memory.put", "a", .{ .memory_id = "900", .embedding = s.storage_embedding, .content = "still written" }, &try s.id(), false);
    defer t.allocator.free(put);
    try s.committed(owner, put);
    const successes = owner.snapshot_successes.load(.acquire);
    const deadline = time.nanoTimestamp() + 20 * std.time.ns_per_s;
    while (owner.snapshot_successes.load(.acquire) == successes) {
        try time.check(deadline);
        time.sleep(1_000_000);
    }
    try t.expect(!owner.snapshot_failed.load(.acquire));
    try owner.shutdown(time.nanoTimestamp() + 5 * std.time.ns_per_s); // A fenced owner fails here, and is left unreleased.
    try owner.destroy();
}

/// Waits until `value` reads `wanted`; returns when it was seen.
fn seen(value: anytype, wanted: anytype) !i128 {
    const deadline = time.nanoTimestamp() + 30 * std.time.ns_per_s;
    while (value.load(.acquire) != wanted) {
        try time.check(deadline);
        time.sleep(100_000);
    }
    return time.nanoTimestamp();
}

test "after a scheduled checkpoint the scheduler leaves snapshot.lock free at least as long as it held it" {
    var root = try s.Root.create();
    defer root.deinit();
    const owner = try Engine.open(t.allocator, root.path);
    defer s.stop(owner);
    try load(owner, 12, 4 * 1024 * 1024);
    owner.journal.disk.unsnapshotted_bytes.store(1 << 40, .release); // Due again the moment it publishes.
    const started = try seen(&owner.snapshot_requests, 1);
    const finished = try seen(&owner.snapshot_successes, 1);
    _ = try seen(&owner.snapshot_requests, 0);
    const again = try seen(&owner.snapshot_requests, 1);
    try t.expect(again - finished >= finished - started);
}
