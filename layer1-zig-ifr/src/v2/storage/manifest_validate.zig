const std = @import("std");
const m = @import("manifest.zig");
const io = @import("io.zig");
const uuid = @import("uuid.zig");

pub fn validate(body: m.Body) !void {
    if (body.version != 2 or !std.mem.eql(u8, body.intent_encoding, "MFN-CI2") or !std.mem.eql(u8, body.owner, "layer1")) return error.UnsupportedStorage;
    _ = try uuid.parse(body.store_generation, false);
    if (body.sealed_segments.len + body.retired_files.len > 4096) return error.Capacity;
    try walName(body.active_path);
    var next: u64 = 1;
    if (body.snapshot) |snapshot| next = try snapshotNext(snapshot);
    for (body.sealed_segments, 0..) |segment, index| {
        try walName(segment.file.path);
        try unique(body, segment.file.path, index);
        if (segment.starting_sequence != next or segment.ending_sequence < next or segment.file.bytes < 24) return error.CorruptStorage;
        next = try std.math.add(u64, segment.ending_sequence, 1);
    }
    if (body.active_starting_sequence != next) return error.CorruptStorage;
    for (body.retired_files, 0..) |file, index| {
        try fileName(file.path);
        try unique(body, file.path, body.sealed_segments.len);
        for (body.retired_files[0..index]) |prior| if (std.mem.eql(u8, file.path, prior.path)) return error.CorruptStorage;
    }
    if (body.snapshot) |snapshot| if (std.mem.eql(u8, snapshot.file.path, body.active_path)) return error.CorruptStorage;
}

fn unique(body: m.Body, path: []const u8, before: usize) !void {
    if (std.mem.eql(u8, path, body.active_path)) return error.CorruptStorage;
    if (body.snapshot) |snapshot| if (std.mem.eql(u8, snapshot.file.path, path)) return error.CorruptStorage;
    for (body.sealed_segments[0..before]) |prior| if (std.mem.eql(u8, path, prior.file.path)) return error.CorruptStorage;
}

fn snapshotNext(snapshot: m.Snapshot) !u64 {
    _ = try uuid.parse(snapshot.checkpoint_id, false);
    var name: [80]u8 = undefined;
    const expected = try std.fmt.bufPrint(&name, "checkpoint-{s}.mdb", .{snapshot.checkpoint_id});
    if (!std.mem.eql(u8, snapshot.file.path, expected) or snapshot.file.bytes == 0 or snapshot.receipt_cutoff_us > snapshot.created_at_us) return error.CorruptStorage;
    return std.math.add(u64, snapshot.covered_sequence, 1);
}

pub fn fileName(name: []const u8) !void {
    try io.safeName(name);
    if (std.mem.startsWith(u8, name, "checkpoint-") and std.mem.endsWith(u8, name, ".mdb")) {
        _ = try uuid.parse(name[11 .. name.len - 4], false);
        return;
    }
    try walName(name);
}

pub fn walName(name: []const u8) !void {
    try io.safeName(name);
    if (std.mem.eql(u8, name, "journal.v2")) return;
    if (!std.mem.endsWith(u8, name, ".v2")) return error.CorruptStorage;
    const start: usize = if (std.mem.startsWith(u8, name, "wal-")) 4 else if (std.mem.startsWith(u8, name, "pin-wal-")) 8 else return error.CorruptStorage;
    if (name.len < start + 3) return error.CorruptStorage;
    _ = try uuid.parse(name[start .. name.len - 3], false);
}
