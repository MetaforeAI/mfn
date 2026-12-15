//! Native admission prepares a record from its authentic next receipt identity.
const std = @import("std");
const p = @import("../protocol/payload.zig");
const model = @import("../record.zig");

pub fn withPrevious(a: std.mem.Allocator, input: p.Put, descriptor: p.Descriptor, origin: model.ReceiptIdentity, now_us: u64, previous: ?model.Canonical) ![]u8 {
    return withExperience(a, input, descriptor, origin, now_us, null, null, previous);
}

pub fn withOccurred(a: std.mem.Allocator, input: p.Put, descriptor: p.Descriptor, origin: model.ReceiptIdentity, now_us: u64, occurred_at_us: ?u64, previous: ?model.Canonical) ![]u8 {
    return withExperience(a, input, descriptor, origin, now_us, occurred_at_us, null, previous);
}

pub fn withExperience(a: std.mem.Allocator, input: p.Put, descriptor: p.Descriptor, origin: model.ReceiptIdentity, now_us: u64, occurred_at_us: ?u64, session: ?p.Session, previous: ?model.Canonical) ![]u8 {
    try input.validate();
    try origin.validate();
    try descriptor.vector_space.validate();
    if (session) |sess| try sess.validate();
    const embedding = input.embedding orelse return error.MissingVector;
    try descriptor.vector_space.validateVector(embedding);
    var revision: [20]u8 = undefined;
    var attention: model.Attention = if (previous) |old| old.attention else .{ .activation = 1, .updated_at_us = now_us, .half_life_us = 604_800_000_000 };
    if (previous != null) @import("../telemetry/attention.zig").reinforce(&attention, now_us);
    const created_at_us = if (previous) |old| old.created_at_us else now_us;
    const resolved_occurred = if (previous) |old| old.occurred_at_us else (occurred_at_us orelse created_at_us);
    const resolved_session = if (previous) |old| old.session else session;
    const record: model.Canonical = .{
        .format_version = 1,
        .content_revision = try std.fmt.bufPrint(&revision, "{d}", .{origin.sequence}),
        .provenance = .{ .layer = 1, .receipt = origin },
        .memory = .{
            .memory_id = input.memory_id,
            .content = input.content,
            .embedding = embedding,
            .tags = input.tags,
            .metadata = input.metadata,
            .retention = .{ .pinned = input.retention.pinned, .expires_at_us = input.retention.expires_at_us },
            .context_embedding = input.context_embedding,
        },
        .created_at_us = created_at_us,
        .occurred_at_us = resolved_occurred,
        .last_accessed_at_us = if (previous) |old| @max(old.last_accessed_at_us, now_us) else now_us,
        .access_count = if (previous) |old| old.access_count else 0,
        .attention = attention,
        .telemetry_receipt = origin,
        .session = resolved_session,
    };
    try record.validate();
    // Reserve bounded envelope/origin/durability decoration; never truncate reads.
    return @import("../protocol/output.zig").encode(a, record, @import("../protocol/json.zig").max_bytes - 4096);
}
