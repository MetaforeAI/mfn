const response_model = @import("../protocol/response.zig");
pub fn response(request_id: []const u8, err: anyerror) response_model.Response {
    const code: []const u8 = switch (err) {
        error.Conflict, error.PoolConflict => "conflict",
        error.UnverifiedColdOffload => "unverified_cold_offload",
        error.ColdIntegrityMismatch => "cold_integrity_mismatch",
        error.EmbedderMismatch => "embedder_mismatch",
        error.Capacity, error.ReceiptCapacity, error.PinCapacity, error.ResponseTooLarge => "capacity",
        error.Deadline => "deadline",
        error.Overloaded, error.AdmissionPaused, error.Locked => "overloaded",
        error.DurabilityUnconfirmed => "durability_unconfirmed",
        error.DurabilityFailed => "durability_failed",
        error.WriterFailed, error.Closed, error.OutOfMemory, error.StorageIo, error.NoSpace, error.SchedulerFailed, error.RuntimeFailed, error.CorruptStorage, error.UnsupportedStorage, error.OutdatedStoreFormat, error.NotFound => "unavailable",
        error.PoolNotFound, error.MemoryNotFound => "not_found",
        else => "invalid_request",
    };
    const retryable = switch (err) {
        error.Deadline, error.Overloaded, error.AdmissionPaused, error.Locked, error.OutOfMemory => true,
        else => false,
    };
    return .{ .request_id = request_id, .status = .@"error", .@"error" = .{ .code = code, .message = code, .retryable = retryable } };
}
