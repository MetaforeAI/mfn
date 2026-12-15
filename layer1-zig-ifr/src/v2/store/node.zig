const std = @import("std");
const model = @import("../record.zig");
const json = @import("../protocol/json.zig");
const Budget = @import("budget.zig").Budget;
pub const Node = struct {
    references: std.atomic.Value(usize) = .init(1),
    budget: *Budget,
    shared: *@import("shared.zig").Shared,
    record: model.Canonical,
    id: u64,
    content_hash: u64,
    doc_len: u32 = 0,
    next: ?*Node = null,
    pub const create = createNode;
    pub const retain = implRetain;
    pub const release = implRelease;
    pub const view = retainView;
};
// No mutable storage or lifetime account is returned through safe read methods.
pub const View = struct {
    handle: *const anyopaque,
    pub fn encode(self: View, a: std.mem.Allocator) ![]u8 {
        return @import("../protocol/output.zig").encode(a, viewed(self).record, json.max_bytes);
    }
    pub fn content(self: View) []const u8 {
        return viewed(self).record.memory.content;
    }
    pub fn id(self: View) u64 {
        return viewed(self).id;
    }
    pub fn snapshot(self: View) model.Canonical {
        return viewed(self).record;
    }
    pub fn origins(self: View) !struct { content: @import("../storage/identity.zig").Identity, telemetry: @import("../storage/identity.zig").Identity } {
        return .{ .content = try @import("../storage/identity.zig").Identity.from(viewed(self).record.provenance.receipt), .telemetry = try @import("../storage/identity.zig").Identity.from(viewed(self).record.telemetry_receipt) };
    }
    pub fn clone(self: View) View {
        @constCast(viewed(self)).retain();
        _ = viewed(self).budget.held_views.fetchAdd(1, .monotonic);
        return self;
    }
    pub fn deinit(self: View) void {
        _ = viewed(self).budget.held_views.fetchSub(1, .release);
        @constCast(viewed(self)).release();
    }
};

fn viewed(self: View) *const Node {
    return @ptrCast(@alignCast(self.handle));
}

fn createNode(budget: *Budget, body: []const u8) !*Node {
    const a = budget.allocator();
    const shared = try @import("shared.zig").Shared.create(budget, body);
    errdefer shared.release();
    const record = shared.record;
    const self = try a.create(Node);
    self.* = .{
        .budget = budget,
        .shared = shared,
        .record = record,
        .id = try model.positive(record.memory.memory_id),
        .content_hash = @import("../../kernel/hash.zig").murmurHash3(0x12345678)(record.memory.content),
    };
    budget.retain();
    return self;
}

fn implRetain(self: *Node) void {
    _ = self.references.fetchAdd(1, .monotonic);
}

fn implRelease(self: *Node) void {
    if (self.references.fetchSub(1, .acq_rel) != 1) return;
    const budget = self.budget;
    self.shared.release();
    budget.allocator().destroy(self);
    budget.release();
}

fn retainView(self: *Node) View {
    self.retain();
    _ = self.budget.held_views.fetchAdd(1, .monotonic);
    return .{ .handle = self };
}
