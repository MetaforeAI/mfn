const std = @import("std");
const record = @import("../record.zig");
pub const Status = enum { ok, accepted, pending, committed, partial, @"error" };
pub const WireError = struct { code: []const u8, message: []const u8, retryable: bool };
pub const Receipt = struct {
    store_generation: []const u8,
    writer_epoch: []const u8,
    sequence: u64,
    operation_id: []const u8,
    state: record.ReceiptState,
};
pub const Response = struct {
    version: u8 = 2,
    request_id: []const u8,
    status: Status,
    result: ?std.json.Value = null,
    @"error": ?WireError = null,
    receipts: []const Receipt = &.{},
    pub const validateFor = validate;
    pub const jsonStringify = stringify;
};

fn validate(self: Response, request_id: []const u8) !void {
    try @import("../validation.zig").requestId(self.request_id);
    if (self.version != 2 or !std.mem.eql(u8, self.request_id, request_id)) return error.Correlation;
    if ((self.status == .@"error") != (self.@"error" != null)) return error.InvalidResponse;
    if (self.status == .@"error" and self.result != null) return error.InvalidResponse;
    const mutation = self.status == .accepted or self.status == .pending or self.status == .committed;
    if (mutation and self.receipts.len == 0) return error.MissingReceipt;
    for (self.receipts) |receipt| {
        try (record.ReceiptIdentity{
            .store_generation = receipt.store_generation,
            .writer_epoch = receipt.writer_epoch,
            .sequence = receipt.sequence,
            .operation_id = receipt.operation_id,
        }).validate();
        if (self.status == .committed and receipt.state != .committed) return error.FalseCommitment;
    }
}

fn stringify(self: Response, s: *std.json.Stringify) !void {
    try s.beginObject();
    try s.objectField("version");
    try s.write(self.version);
    try s.objectField("request_id");
    try s.write(self.request_id);
    try s.objectField("status");
    try s.write(self.status);
    if (self.result) |result| {
        try s.objectField("result");
        try s.write(result);
    }
    if (self.@"error") |err| {
        try s.objectField("error");
        try s.write(err);
    }
    if (self.receipts.len != 0) {
        try s.objectField("receipts");
        try s.write(self.receipts);
    }
    try s.endObject();
}

pub fn encode(a: std.mem.Allocator, response: Response, request_id: []const u8) ![]u8 {
    try response.validateFor(request_id);
    return @import("output.zig").encode(a, response, @import("json.zig").max_bytes);
}
