//! Streaming bounded commit validation; re-read committed groups one event at a time.
const std = @import("std");
const io = @import("io.zig");
const wal = @import("wal.zig");
const uuid = @import("uuid.zig");
pub const Report = struct { sequence: u64, end: u64 };
const Group = struct { count: usize = 0, bytes: usize = 0, start: u64 = 24 };
const Kind = enum { event, commit };

pub fn replay(a: std.mem.Allocator, fd: c_int, generation: uuid.Uuid, starting: u64, sealed_end: ?u64, consumer: anytype) !Report {
    try @import("files.zig").verifyHeader(fd, generation);
    var result: Report = .{ .sequence = starting - 1, .end = 24 };
    var position: u64 = 24;
    var group: Group = .{};
    while (try wal.load(a, fd, position)) |loaded| {
        defer loaded.deinit();
        const tag = std.meta.stringToEnum(Kind, try wal.kind(loaded)) orelse return error.CorruptStorage;
        switch (tag) {
            .event => {
                const item = try wal.event(loaded);
                try validateEvent(item, generation, try std.math.add(u64, result.sequence, group.count + 1));
                group.count += 1;
                group.bytes += @intCast(loaded.end - position);
                if (group.count > 1024 or group.bytes > 64 * 1024 * 1024) return error.CorruptStorage;
            },
            .commit => {
                const commit = try @import("../protocol/json.zig").typed(wal.Commit, loaded.owner.arena.allocator(), loaded.owner.value);
                if (loaded.attachment.len != 0 or group.count == 0 or commit.count != group.count or commit.sequence != result.sequence + group.count) return error.CorruptStorage;
                try applyGroup(a, fd, group, consumer);
                result = .{ .sequence = commit.sequence, .end = loaded.end };
                group = .{ .start = loaded.end };
            },
        }
        position = loaded.end;
    }
    if (sealed_end) |ending| {
        const size = (try io.stat(fd)).st_size;
        if (group.count != 0 or result.sequence != ending or result.end != size) return error.CorruptStorage;
    }
    return result;
}

fn validateEvent(item: wal.Event, generation: uuid.Uuid, sequence: u64) !void {
    const identity = try @import("identity.zig").Identity.from(item.receipt);
    if (identity.sequence != sequence or !std.mem.eql(u8, &identity.generation, &generation)) return error.CorruptStorage;
}

fn applyGroup(a: std.mem.Allocator, fd: c_int, group: Group, consumer: anytype) !void {
    var position = group.start;
    for (0..group.count) |_| {
        const loaded = try wal.load(a, fd, position) orelse return error.CorruptStorage;
        defer loaded.deinit();
        try consumer.event(try wal.event(loaded), loaded.attachment);
        position = loaded.end;
    }
}
