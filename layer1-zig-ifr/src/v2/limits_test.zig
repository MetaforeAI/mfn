//! AST limits for maintained IFR v2/kernel/native/FFI code; source drift is checked.
const std = @import("std");
const testing = std.testing;
const Ast = std.zig.Ast;
const Span = struct { first: u32, last: u32 };

const sources = @import("limits_sources.zig").sources;

test "maintained v2 and kernel code obeys size and control nesting limits" {
    for (sources) |entry| {
        const source = entry.bytes;
        try testing.expect(std.mem.count(u8, source, "\n") <= 500);
        var tree = try Ast.parse(testing.allocator, source, .zig);
        defer tree.deinit(testing.allocator);
        try testing.expectEqual(0, tree.errors.len);
        checkTree(&tree) catch |err| {
            std.debug.print("Source limits: {s}\n", .{entry.path});
            return err;
        };
    }
}

fn checkTree(tree: *const Ast) !void {
    var controls: std.ArrayList(Span) = .empty;
    defer controls.deinit(testing.allocator);
    for (tree.nodes.items(.tag), 0..) |tag, index| {
        const node: Ast.Node.Index = @enumFromInt(index);
        const span = Span{ .first = tree.firstToken(node), .last = tree.lastToken(node) };
        if (tag == .fn_decl or tag == .test_decl or std.mem.startsWith(u8, @tagName(tag), "container_decl")) {
            const first = tree.tokens.items(.start)[span.first];
            const last = tree.tokens.items(.start)[span.last];
            const lines = std.mem.count(u8, tree.source[first..last], "\n") + 1;
            if (lines > 50) std.debug.print("Definition at line {d}: {d} lines\n", .{ std.mem.count(u8, tree.source[0..first], "\n") + 1, lines });
            try testing.expect(lines <= 50);
        }
        if (isControl(tag)) try controls.append(testing.allocator, span);
    }
    try checkNesting(controls.items);
}

fn isControl(tag: Ast.Node.Tag) bool {
    return switch (tag) {
        .@"if", .if_simple, .@"while", .while_simple, .while_cont, .@"for", .for_simple, .@"switch", .switch_comma => true,
        else => false,
    };
}

fn checkNesting(controls: []const Span) !void {
    for (controls) |inner| {
        var depth: usize = 0;
        for (controls) |outer| {
            if (outer.first <= inner.first and outer.last >= inner.last) depth += 1;
        }
        try testing.expect(depth <= 3);
    }
}
