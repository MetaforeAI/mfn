const std = @import("std");
const json = @import("json.zig");
const actions = @import("action.zig");
const valid = @import("../validation.zig");
pub const Durability = enum { accepted, committed };
pub const Envelope = struct {
    version: u8,
    request_id: []const u8,
    operation: []const u8,
    pool_id: ?[]const u8 = null,
    payload: std.json.Value,
    timeout_ms: ?u64 = null,
    operation_id: ?[]const u8 = null,
    durability: ?Durability = null,
};
pub const Request = struct {
    envelope: Envelope,
    action: actions.Action,
    owner: std.json.Parsed(std.json.Value),
    pub fn deinit(self: Request) void {
        self.owner.deinit();
    }
    pub fn deadline(self: Request, first_byte_ns: i128) i128 {
        return first_byte_ns + @as(i128, self.envelope.timeout_ms orelse 5000) * std.time.ns_per_ms;
    }
};
pub const Rejection = struct {
    request_id: []const u8,
    cause: anyerror,
    owner: std.json.Parsed(std.json.Value),
    pub fn deinit(self: Rejection) void {
        self.owner.deinit();
    }
    pub fn response(self: Rejection) @import("response.zig").Response {
        const exhausted = self.cause == error.OutOfMemory;
        return .{ .request_id = self.request_id, .status = .@"error", .@"error" = .{
            .code = if (exhausted) "unavailable" else "invalid_request",
            .message = if (exhausted) "request allocation failed" else "invalid v2 request",
            .retryable = exhausted,
        } };
    }
};
pub const Decoded = union(enum) { request: Request, rejection: Rejection };

/// Native adapters use this: valid correlation survives payload/envelope errors.
/// Malformed JSON or an invalid/missing ID is not guessed; discard the peer.
pub fn decode(a: std.mem.Allocator, body: []const u8, now_us: u64) !Decoded {
    const owner = try json.parse(a, body);
    errdefer owner.deinit();
    if (owner.value != .object) return error.InvalidJson;
    const id = owner.value.object.get("request_id") orelse return error.InvalidIdentifier;
    if (id != .string) return error.InvalidIdentifier;
    try valid.requestId(id.string);
    const result = assemble(owner, now_us) catch |cause| return .{ .rejection = .{
        .request_id = id.string,
        .cause = cause,
        .owner = owner,
    } };
    return .{ .request = result };
}

fn assemble(owner: std.json.Parsed(std.json.Value), now_us: u64) !Request {
    const arena = owner.arena.allocator();
    var envelope = try json.typed(Envelope, arena, owner.value);
    const sanitized = try @import("private.zig").sanitize(arena, envelope);
    const tag = try validate(sanitized, now_us);
    // UUID identity is independent of hexadecimal spelling, like Rust/Go UUID.
    if (envelope.operation_id) |id| envelope.operation_id = try lower(arena, id);
    var action = try actions.decode(arena, tag, sanitized.payload);
    try normalizeIds(arena, &action);
    return .{ .envelope = envelope, .action = action, .owner = owner };
}

fn validate(e: Envelope, now_us: u64) !actions.Tag {
    if (e.version != 2) return error.UnsupportedVersion;
    try valid.requestId(e.request_id);
    const tag = std.meta.stringToEnum(actions.Tag, e.operation) orelse return error.UnsupportedOperation;
    if (actions.pooled(tag) != (e.pool_id != null)) return error.InvalidScope;
    if (e.pool_id) |pool| try valid.poolId(pool);
    if (e.timeout_ms) |timeout| if (timeout == 0 or timeout > 30_000) return error.InvalidTimeout;
    if (e.payload != .object) return error.InvalidPayload;
    if (actions.mutation(tag)) {
        try valid.operationAt(e.operation_id orelse return error.MissingOperationId, now_us);
    } else if (e.operation_id != null or e.durability != null) return error.ReadMutationFields;
    return tag;
}

fn lower(a: std.mem.Allocator, id: []const u8) ![]const u8 {
    const copy = try a.dupe(u8, id);
    for (copy) |*byte| byte.* = std.ascii.toLower(byte.*);
    return copy;
}

fn normalizeIds(a: std.mem.Allocator, action: *actions.Action) !void {
    switch (action.*) {
        .@"operation.get" => |*value| value.operation_id = try lower(a, value.operation_id),
        .@"admin.checkpoint.pin", .@"admin.checkpoint.release" => |*value| value.lease_id = try lower(a, value.lease_id),
        else => {},
    }
}
