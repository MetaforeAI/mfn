const std = @import("std");
const json = @import("../protocol/json.zig");
const output = @import("../protocol/output.zig");
const uuid = @import("uuid.zig");
pub const File = struct { path: []const u8, bytes: u64, sha256: [32]u8 };
pub const Segment = struct { file: File, starting_sequence: u64, ending_sequence: u64 };
pub const Snapshot = struct { checkpoint_id: []const u8, created_at_us: u64, covered_sequence: u64, receipt_cutoff_us: u64, file: File };
pub const Body = struct {
    version: u8,
    intent_encoding: []const u8,
    owner: []const u8,
    store_generation: []const u8,
    snapshot: ?Snapshot,
    sealed_segments: []const Segment,
    active_path: []const u8,
    active_starting_sequence: u64,
    retired_files: []const File,
};
pub const Manifest = struct { body: Body, sha256: [32]u8 };
pub const Root = struct {
    owner: std.json.Parsed(std.json.Value),
    value: Manifest,
    pub const parse = implParse;
    pub const make = implMake;
    pub fn deinit(self: Root) void {
        self.owner.deinit();
    }
};

pub fn digest(a: std.mem.Allocator, item: anytype) ![32]u8 {
    var arena = std.heap.ArenaAllocator.init(a);
    defer arena.deinit();
    const value = try @import("../protocol/normalized.zig").value(arena.allocator(), item);
    return @import("../intent.zig").hash(a, value);
}

fn implParse(a: std.mem.Allocator, bytes: []const u8) !Root {
    if (bytes.len > 1024 * 1024) return error.Capacity;
    const owner = try json.parse(a, bytes);
    errdefer owner.deinit();
    const value = try json.typed(Manifest, owner.arena.allocator(), owner.value);
    try @import("manifest_validate.zig").validate(value.body);
    if (!std.mem.eql(u8, &value.sha256, &try digest(a, value.body))) return error.CorruptStorage;
    return .{ .owner = owner, .value = value };
}

fn implMake(a: std.mem.Allocator, body: Body) !Root {
    const bytes = try output.encode(a, Manifest{ .body = body, .sha256 = try digest(a, body) }, 1024 * 1024);
    defer a.free(bytes);
    return implParse(a, bytes);
}

pub fn initial(a: std.mem.Allocator, generation: uuid.Uuid) !Root {
    const id = uuid.text(generation);
    return implMake(a, .{ .version = 2, .intent_encoding = "MFN-CI2", .owner = "layer1", .store_generation = &id, .snapshot = null, .sealed_segments = &.{}, .active_path = "journal.v2", .active_starting_sequence = 1, .retired_files = &.{} });
}
