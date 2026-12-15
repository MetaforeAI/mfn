//! Native IFR v2 only. No seeded records, legacy auto-detection or global cleanup.
const std = @import("std");
const Engine = @import("v2/owner/engine.zig").Engine;

pub fn main(init: std.process.Init) void {
    const args = init.minimal.args.toSlice(init.arena.allocator()) catch std.process.exit(1);
    if (args.len != 1) {
        std.debug.print("IFR v2 accepts canonical MFN_* environment configuration only.\n", .{});
        std.process.exit(1);
    }
    run() catch |err| {
        if (err == error.OutdatedStoreFormat) std.debug.print(outdated, .{});
        std.debug.print("IFR v2 owner failed ({s}); shutdown is NOT reported clean.\n", .{@errorName(err)});
        std.process.exit(1);
    };
}

const outdated =
    \\The layer 1 store under MFN_DATA_DIR/layer1 was written in stored format 1 (records kept
    \\uncompressed, bare JSON bodies). This build reads stored format 2 only (compressed content,
    \\binary embeddings) and does not migrate: the store was left untouched and is not opened.
    \\
;

fn run() !void {
    const config = try @import("v2/runtime/config.zig").load();
    const owner = try Engine.open(std.heap.c_allocator, config.data);
    const served = @import("v2/runtime/server.zig").serve(owner, config.runtime);
    if (served) |_| {
        try owner.destroy();
    } else |err| {
        owner.destroy() catch {}; // Can release stopped failed owners, never active/stalled tasks.
        return err;
    }
}
