//! Durable explicitly released leases. Never garbage-collect unknown files.
const std = @import("std");
const j = @import("journal.zig");
const io = @import("io.zig");
const m = @import("manifest.zig");
const uuid = @import("uuid.zig");
const json = @import("../protocol/json.zig");
const directory = @import("directory.zig");
pub const Lease = struct { lease_id: []const u8, boundary: @import("view.zig").Boundary, manifest: m.Manifest, active_file: m.File, sha256: [32]u8 };
pub const Owned = struct {
    owner: std.json.Parsed(std.json.Value),
    value: Lease,
    pub fn deinit(self: Owned) void {
        self.owner.deinit();
    }
};

fn parse(a: std.mem.Allocator, bytes: []const u8) !Owned {
    if (bytes.len > 1024 * 1024) return error.Capacity;
    const owner = try json.parse(a, bytes);
    errdefer owner.deinit();
    const lease = try json.typed(Lease, owner.arena.allocator(), owner.value);
    _ = try uuid.parse(lease.lease_id, false);
    try @import("manifest_validate.zig").validate(lease.manifest.body);
    if (!std.mem.eql(u8, &lease.manifest.sha256, &try m.digest(a, lease.manifest.body))) return error.CorruptStorage;
    var empty = lease;
    empty.sha256 = @splat(0);
    if (!std.mem.eql(u8, &lease.sha256, &try m.digest(a, empty))) return error.CorruptStorage;
    if (!std.mem.eql(u8, lease.boundary.store_generation, lease.manifest.body.store_generation) or lease.boundary.sequence == std.math.maxInt(u64)) return error.CorruptStorage;
    if (lease.boundary.sequence + 1 != lease.manifest.body.active_starting_sequence or lease.active_file.bytes != 24 or !std.mem.eql(u8, lease.active_file.path, lease.manifest.body.active_path)) return error.CorruptStorage;
    return .{ .owner = owner, .value = lease };
}

pub fn read(a: std.mem.Allocator, dir: io.Dir, name: []const u8) !Owned {
    const fd = try dir.file(name, false);
    defer _ = io.c.close(fd);
    const bytes = try io.readAll(a, fd, 1024 * 1024);
    defer a.free(bytes);
    const lease = try parse(a, bytes);
    errdefer lease.deinit();
    var expected: [48]u8 = undefined;
    if (!std.mem.eql(u8, name, try std.fmt.bufPrint(&expected, "{s}.json", .{lease.value.lease_id}))) return error.CorruptStorage;
    return lease;
}

pub fn list(a: std.mem.Allocator, dir: io.Dir) !std.ArrayList(Owned) {
    const names = try directory.names(a, dir, 8192);
    defer a.free(names);
    defer directory.freeNames(a, names);
    var leases: std.ArrayList(Owned) = .empty;
    errdefer {
        for (leases.items) |lease| lease.deinit();
        leases.deinit(a);
    }
    for (names) |name| {
        if (std.mem.startsWith(u8, name, "pending-")) continue;
        if (leases.items.len == 128) return error.PinCapacity;
        const lease = try read(a, dir, name);
        errdefer lease.deinit();
        try leases.append(a, lease);
    }
    return leases;
}

pub fn validateAll(self: *j.Journal) !void {
    const dir = try self.disk.dir.child("pins");
    defer dir.close();
    var leases = try list(self.allocator, dir);
    defer leases.deinit(self.allocator);
    defer for (leases.items) |lease| lease.deinit();
    for (leases.items) |lease| try validateLease(self, lease.value);
}

fn validateLease(self: *j.Journal, lease: Lease) !void {
    if (!std.mem.eql(u8, &try uuid.parse(lease.boundary.store_generation, false), &self.disk.generation)) return error.CorruptStorage;
    const source = try @import("view.zig").View.open(self.allocator, self.disk.dir, lease.manifest.body);
    defer source.close();
    try @import("files.zig").verify(source.files[source.files.len - 1], lease.active_file);
    try @import("files.zig").verifyHeader(source.files[source.files.len - 1], self.disk.generation);
}

pub fn pin(self: *j.Journal, lease_id: []const u8, deadline: i128) !Owned {
    _ = try uuid.parse(lease_id, false);
    try self.disk_mutex.lockUntil(deadline);
    defer self.disk_mutex.unlock();
    try j.healthy(self);
    const dir = try self.disk.dir.child("pins");
    defer dir.close();
    var buffer: [48]u8 = undefined;
    const name = try std.fmt.bufPrint(&buffer, "{s}.json", .{lease_id});
    if (try dir.exists(name)) {
        const existing = try read(self.allocator, dir, name);
        errdefer existing.deinit();
        try validateLease(self, existing.value);
        return existing;
    }
    var leases = try list(self.allocator, dir);
    defer leases.deinit(self.allocator);
    defer for (leases.items) |lease| lease.deinit();
    if (leases.items.len == 128) return error.PinCapacity;
    try self.disk.seal();
    const lease = try create(self, lease_id);
    errdefer lease.deinit();
    errdefer if (!self.disk.failure.load(.acquire)) {
        @import("candidate.zig").remove(self.disk.dir, lease.value.active_file.path);
    };
    try @import("../../platform/time.zig").check(deadline);
    const bytes = try @import("../protocol/output.zig").encode(self.allocator, lease.value, 1024 * 1024);
    defer self.allocator.free(bytes);
    directory.atomicWrite(self.allocator, dir, name, bytes) catch |err| {
        self.disk.failure.store(true, .release); // Publication may have happened; preserve candidate and fail closed.
        return err;
    };
    return lease;
}

fn create(self: *j.Journal, lease_id: []const u8) !Owned {
    var name_buffer: [80]u8 = undefined;
    const name = try std.fmt.bufPrint(&name_buffer, "pin-wal-{s}.v2", .{uuid.text(try uuid.random())});
    const fd = try self.disk.dir.file(name, true);
    defer _ = io.c.close(fd);
    errdefer @import("candidate.zig").remove(self.disk.dir, name);
    try @import("files.zig").header(fd, self.disk.generation);
    try self.disk.dir.sync();
    var body = self.disk.root.value.body;
    body.active_path = name;
    body.retired_files = &.{};
    const root = try m.Root.make(self.allocator, body);
    defer root.deinit();
    var lease: Lease = .{ .lease_id = lease_id, .boundary = .{ .store_generation = body.store_generation, .sequence = self.disk.sequence }, .manifest = root.value, .active_file = try @import("files.zig").descriptor(self.disk.dir, name), .sha256 = @splat(0) };
    lease.sha256 = try m.digest(self.allocator, lease);
    const bytes = try @import("../protocol/output.zig").encode(self.allocator, lease, 1024 * 1024);
    defer self.allocator.free(bytes);
    return parse(self.allocator, bytes);
}

pub fn release(self: *j.Journal, lease_id: []const u8, deadline: i128) !void {
    _ = try uuid.parse(lease_id, false);
    try self.disk_mutex.lockUntil(deadline);
    {
        defer self.disk_mutex.unlock();
        try j.healthy(self);
        const dir = try self.disk.dir.child("pins");
        defer dir.close();
        var buffer: [48]u8 = undefined;
        const name = try std.fmt.bufPrint(&buffer, "{s}.json", .{lease_id});
        if (try dir.exists(name)) {
            const lease = try read(self.allocator, dir, name);
            defer lease.deinit();
            try validateLease(self, lease.value);
            try retirePin(self, lease.value.active_file);
            try directory.remove(dir, name);
        }
    }
    try collect(self, deadline);
}

fn retirePin(self: *j.Journal, file: m.File) !void {
    const body = self.disk.root.value.body;
    for (body.retired_files) |old| if (std.mem.eql(u8, old.path, file.path)) return;
    var retired: std.ArrayList(m.File) = .empty;
    defer retired.deinit(self.allocator);
    try retired.appendSlice(self.allocator, body.retired_files);
    try retired.append(self.allocator, file);
    var next = body;
    next.retired_files = retired.items;
    const root = try m.Root.make(self.allocator, next);
    errdefer root.deinit();
    try self.disk.install(root);
}

pub const collect = @import("collect.zig").collect;

pub fn protected(leases: []const Owned, name: []const u8) bool {
    for (leases) |lease| {
        const body = lease.value.manifest.body;
        if (std.mem.eql(u8, lease.value.active_file.path, name)) return true;
        if (body.snapshot) |snapshot| if (std.mem.eql(u8, snapshot.file.path, name)) return true;
        for (body.sealed_segments) |segment| if (std.mem.eql(u8, segment.file.path, name)) return true;
    }
    return false;
}
