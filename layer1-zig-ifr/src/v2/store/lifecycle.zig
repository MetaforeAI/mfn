const std = @import("std");
const model = @import("../telemetry/model.zig");
const Candidate = @import("../lifecycle.zig").ExpiryCandidate;
const Tx = @import("transaction.zig").Transaction;

pub fn matches(source: @import("../record.zig").Canonical, candidate: Candidate) bool {
    return model.same(source, candidate.provenance) and std.mem.eql(u8, source.content_revision, candidate.content_revision) and
        !source.memory.retention.pinned and source.memory.retention.expires_at_us == candidate.expires_at_us;
}

pub fn expiry(tx: *Tx, candidate: Candidate, cutoff: u64) !void {
    if (tx.change != null) return error.AlreadyPrepared;
    try candidate.validate();
    if (cutoff < candidate.expires_at_us) return error.CorruptStorage;
    const pool = tx.registry.pools.get(candidate.pool_id) orelse {
        tx.change = .none;
        return;
    };
    const id = try @import("../record.zig").positive(candidate.memory_id);
    if (pool.records.get(id)) |node| {
        if (!matches(node.record, candidate)) {
            tx.change = .none;
            return;
        }
        try tx.prepareDelete(candidate.pool_id, id);
        return;
    }
    const meta = pool.zone.warm.get(id) orelse {
        tx.change = .none;
        return;
    };
    const dir = tx.registry.data_dir orelse {
        tx.change = .none;
        return;
    };
    var arena = std.heap.ArenaAllocator.init(tx.registry.budget.parent);
    defer arena.deinit();
    const rec = try @import("zone.zig").disk.loadWarmRecord(arena.allocator(), dir, pool.id, id, meta.payload_sha256);
    if (!matches(rec, candidate)) {
        tx.change = .none;
        return;
    }
    try tx.prepareDelete(candidate.pool_id, id);
}
