const std = @import("std");
const db = @import("lmdb.zig");
const json = @import("../protocol/json.zig");
const view = @import("view.zig");
pub const Metadata = struct { boundary: view.Boundary, receipt_cutoff_us: u64 };
pub const Reader = struct {
    env: db.Env,
    pub const open = openReader;
    pub fn close(self: Reader) void {
        self.env.close();
    }
};

fn openReader(a: std.mem.Allocator, source: view.View) !Reader {
    const descriptor = source.root.value.body.snapshot orelse return error.CorruptStorage;
    const fd = source.snapshot orelse return error.CorruptStorage;
    var path_buffer: [64]u8 = undefined;
    const path = try std.fmt.bufPrintZ(&path_buffer, "/proc/self/fd/{d}", .{fd});
    const env = try db.open(path, true);
    errdefer env.close();
    var tx = try db.Transaction.begin(&env, true);
    defer tx.abort();
    const bytes = try tx.get(env.metadata, "boundary") orelse return error.CorruptStorage;
    const parsed = try json.parse(a, bytes);
    defer parsed.deinit();
    const metadata = try json.typed(Metadata, parsed.arena.allocator(), parsed.value);
    if (!std.mem.eql(u8, metadata.boundary.store_generation, source.root.value.body.store_generation) or metadata.boundary.sequence != descriptor.covered_sequence or metadata.receipt_cutoff_us != descriptor.receipt_cutoff_us) return error.CorruptStorage;
    return .{ .env = env };
}
