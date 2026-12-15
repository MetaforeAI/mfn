const std = @import("std");
const Engine = @import("engine.zig").Engine;
const Request = @import("../protocol/request.zig").Request;
const values = @import("values.zig");
pub fn execute(self: *Engine, request: Request, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    return switch (request.action) {
        .ping => values.owned(a, .{ .layer = @as(u8, 1), .protocol_version = @as(u8, 2) }),
        .@"health.get" => health(self, a, deadline),
        .@"stats.get" => stats(self, a, deadline),
        .@"pool.get" => pool(self, request.envelope.pool_id.?, a, deadline),
        .@"pool.list" => |page| @import("pools.zig").list(self, page, a, deadline),
        .@"memory.peek" => |reference| memory(self, request.envelope.pool_id.?, reference.memory_id, a, deadline),
        else => error.UnsupportedOperation,
    };
}

fn pool(self: *Engine, name: []const u8, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    try self.registry.mutex.lockUntil(deadline);
    defer self.registry.mutex.unlock();
    const found = self.registry.pools.get(name) orelse return error.PoolNotFound;
    return values.owned(a, .{
        .vector_space = found.descriptor.vector_space,
        .capacity = found.descriptor.capacity,
        .pool_incarnation = found.incarnation,
    });
}

fn memory(self: *Engine, pool_id: []const u8, memory_id: []const u8, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    const id = try @import("../record.zig").positive(memory_id);
    const now = @import("../../platform/time.zig").micros();
    const found = try @import("access.zig").peekAny(self, pool_id, id, now, deadline, a);
    defer found.deinit();
    const body = switch (found) {
        .hot => |view| try view.encode(a),
        .warm => |rec| try @import("../protocol/output.zig").encode(a, rec, @import("../protocol/json.zig").max_bytes),
    };
    var result = try std.json.parseFromSliceLeaky(std.json.Value, a, body, .{ .allocate = .alloc_always, .parse_numbers = false });
    const ids = @import("../storage/identity.zig").Identity;
    const content_origin = switch (found) {
        .hot => |view| (try view.origins()).content,
        .warm => |rec| try ids.from(rec.provenance.receipt),
    };
    const telemetry_origin = switch (found) {
        .hot => |view| (try view.origins()).telemetry,
        .warm => |rec| try ids.from(rec.telemetry_receipt),
    };
    try result.object.put(a, "durability", try values.owned(a, @import("../record.zig").Durability{ .content = self.journal.status(content_origin), .telemetry = self.journal.status(telemetry_origin) }));
    try result.object.put(a, "telemetry", .{ .string = "unobserved" });
    return result;
}

/// No-touch exact hits keep the wire marker without offering read telemetry.
pub fn wire(a: std.mem.Allocator, found: @import("../store/search.zig").Results) !std.json.Value {
    const Hit = struct { memory_id: []const u8, score: f64, telemetry: @import("../record.zig").TelemetryAdmission };
    const hits = try a.alloc(Hit, found.count);
    for (hits, found.hits[0..found.count]) |*hit, item| hit.* = .{ .memory_id = try std.fmt.allocPrint(a, "{d}", .{item.memory_id}), .score = item.score, .telemetry = .unobserved };
    return values.owned(a, .{ .hits = hits, .records_examined = found.records_examined });
}

fn health(self: *Engine, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    const journal = try self.journal.stats(deadline);
    const readiness = try @import("readiness.zig").observe(self, journal, a);
    const fields = @typeInfo(std.meta.Tag(@import("../protocol/action.zig").Action)).@"enum".fields;
    var capabilities: [fields.len][]const u8 = undefined;
    inline for (fields, 0..) |field, index| capabilities[index] = field.name;
    return values.owned(a, .{ .layer = @as(u8, 1), .protocol_version = @as(u8, 2), .ready = readiness.ready, .writer_healthy = readiness.writer, .admission_paused = journal.paused, .snapshot_healthy = readiness.snapshots, .runtime_healthy = readiness.runtime, .recovery_complete = readiness.recovery, .capabilities = &capabilities, .internal_capabilities = &[_][]const u8{ "internal.memory.inspect", "internal.memory.expire", "internal.memory.search", "internal.memory.nearest", "internal.memory.nearest_context", "internal.memory.lexical", "internal.memory.recent", "internal.pool.inspect", "internal.session.recent", "internal.outbox.scan", "internal.outbox.ack", "experience.replicate", "internal.zone.demote", "internal.zone.promote", "internal.zone.stats" }, .readiness_blockers = readiness.blockers });
}

fn stats(self: *Engine, a: std.mem.Allocator, deadline: i128) !std.json.Value {
    var result = try values.owned(a, try self.registry.stats(deadline));
    try result.object.put(a, "journal", try values.owned(a, try self.journal.stats(deadline)));
    try result.object.put(a, "snapshots", try values.owned(a, .{ .successes = self.snapshot_successes.load(.acquire), .failures = self.snapshot_failures.load(.acquire), .inflight_requests = self.snapshot_requests.load(.acquire), .scheduler_stopped = self.scheduler_done.load(.acquire), .healthy = !self.scheduler_failed.load(.acquire) and !self.snapshot_failed.load(.acquire) }));
    try result.object.put(a, "runtime", try values.owned(a, .{ .peer_failures = self.peer_failures.load(.acquire), .internal_failures = self.internal_failures.load(.acquire), .rejected_connections = self.rejected_connections.load(.acquire), .healthy = !self.runtime_failed.load(.acquire) }));
    return result;
}
