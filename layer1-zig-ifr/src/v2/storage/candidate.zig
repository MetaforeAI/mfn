//! Only exact, newly-created unpublished candidates may be removed on failure.
const io = @import("io.zig");

pub fn remove(dir: io.Dir, name: []const u8) void {
    if (dir.exists(name) catch return) @import("directory.zig").remove(dir, name) catch {};
}
