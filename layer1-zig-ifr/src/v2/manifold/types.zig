//! Migrated from inbed (Apache-2.0/MIT, commit 55c3172).
const std = @import("std");
const Crc32c = std.hash.crc.Crc32Iscsi;

pub const RecordId = u64;
pub const StreamId = u32;
pub const NONE_ID: RecordId = std.math.maxInt(RecordId);
pub const SLAB_MAGIC: [8]u8 = "INBEDSLB".*;
pub const SLAB_FORMAT_VER: u16 = 1;
pub const WAL_MAGIC: u32 = 0x4C415749;
pub const LORENTZ_DIM: usize = 16;
pub const LORENTZ_R_MAX: f64 = 8.0;

pub const Error = error{
    InvalidArg,
    GpuDisabled,
    LicenseBlocked,
    AxisContractMismatch,
    CorruptWal,
    CorruptSlabHeader,
    ForbiddenPrecision,
    MissingTestDataDir,
    UnsafeDataDir,
    IoFailure,
    BackendFailure,
};

pub const RecordKind = enum(u8) { chat = 0, code = 1, log = 2, doc = 3, note = 4 };
pub const AxisId = enum(u16) {
    atom = 1,
    ctx = 2,
    state = 3,
    aux_cls = 4,
    k_sparse = 5,
    bm25 = 6,
    hierarchy = 7,
};
pub const Pooling = enum(u8) { none = 0, mean = 1, cls = 2, last = 3 };
pub const LicenseClass = enum(u8) { permissive_gtm = 0, dev_restricted = 1 };
pub const DType = enum(u8) { f32 = 0, f16 = 1, i8 = 2, bin1 = 3, sparse_u16u8 = 4 };
pub const ScaleMode = enum(u8) { none = 0, unit_l2_sym_i8 = 1, per_row_f32_scale = 2 };
pub const QueryMode = enum(u8) { weighted = 0, conjunctive = 1, strict_min = 2, contrast = 3, cone = 4 };
pub const WalOp = enum(u16) {
    insert = 1,
    supersede = 2,
    tombstone = 3,
    dedup_bump = 4,
    axis_swap = 5,
    checkpoint = 6,
};

pub const SlabFlag = struct {
    pub const forbid_fp16: u16 = 1 << 0;
    pub const l2_norm: u16 = 1 << 1;
    pub const empty_prefix: u16 = 1 << 2;
    pub const sealed: u16 = 1 << 3;
};

pub const RecordFlag = struct {
    pub const tombstone: u8 = 1 << 0;
    pub const superseded: u8 = 1 << 1;
    pub const dedup_template: u8 = 1 << 2;
    pub const has_ctx: u8 = 1 << 3;
    pub const has_k_sparse: u8 = 1 << 4;
};

pub const SlabHeader = extern struct {
    magic: [8]u8 = SLAB_MAGIC,
    format_ver: u16 = SLAB_FORMAT_VER,
    axis_id: u16,
    axis_ver: u32,
    model_hash: [32]u8 = .{0} ** 32,
    license_class: u8,
    pooling: u8,
    dtype: u8,
    scale_mode: u8,
    dim: u16,
    coarse_dim: u16,
    flags: u16 = 0,
    row_bytes: u16,
    reserved_a: u32 = 0,
    count: u64 = 0,
    created_ns: i64 = 0,
    reserved_b: [44]u8 = .{0} ** 44,
    header_crc32c: u32 = 0,

    pub fn computeCrc(self: *const SlabHeader) u32 {
        const raw: *const [128]u8 = @ptrCast(self);
        return Crc32c.hash(raw[0..124]);
    }

    pub fn seal(self: *SlabHeader) void {
        self.reserved_a = 0;
        self.reserved_b = .{0} ** 44;
        self.header_crc32c = self.computeCrc();
    }

    pub fn verify(self: *const SlabHeader) Error!void {
        if (!std.mem.eql(u8, &self.magic, &SLAB_MAGIC)) return error.CorruptSlabHeader;
        if (self.format_ver != SLAB_FORMAT_VER) return error.CorruptSlabHeader;
        if (self.header_crc32c != self.computeCrc()) return error.CorruptSlabHeader;
        const forbid = (self.flags & SlabFlag.forbid_fp16) != 0;
        if (forbid and self.dtype == @intFromEnum(DType.f16)) return error.ForbiddenPrecision;
    }
};

pub const MetaSlot = extern struct {
    record_id: RecordId,
    parent_id: RecordId = NONE_ID,
    prev_in_stream: RecordId = NONE_ID,
    supersedes_id: RecordId = NONE_ID,
    content_hash: u64 = 0,
    created_ns: i64 = 0,
    dedup_count: u32 = 1,
    token_len: u32 = 0,
    stream_id: StreamId = 0,
    kind: u8,
    flags: u8 = 0,
    depth: u16 = 0,
};

pub const HierarchySlot = extern struct {
    x_s: [LORENTZ_DIM]f32 = .{0} ** LORENTZ_DIM,
};

pub const KSparseRow64 = extern struct {
    scale: f32 = 1.0,
    ids: [64]u16 = .{0} ** 64,
    weights: [64]u8 = .{0} ** 64,
};

pub const KSparseRow32 = extern struct {
    scale: f32 = 1.0,
    ids: [32]u16 = .{0} ** 32,
    weights: [32]u8 = .{0} ** 32,
};

pub const WalFrameHeader = struct {
    pub const byte_size: usize = 20;

    magic: u32 = WAL_MAGIC,
    op: u16,
    flags: u16 = 0,
    lsn: u64,
    payload_len: u32,

    pub fn encode(self: WalFrameHeader, out: *[byte_size]u8) void {
        std.mem.writeInt(u32, out[0..4], self.magic, .little);
        std.mem.writeInt(u16, out[4..6], self.op, .little);
        std.mem.writeInt(u16, out[6..8], self.flags, .little);
        std.mem.writeInt(u64, out[8..16], self.lsn, .little);
        std.mem.writeInt(u32, out[16..20], self.payload_len, .little);
    }

    pub fn decode(in: *const [byte_size]u8) Error!WalFrameHeader {
        const magic = std.mem.readInt(u32, in[0..4], .little);
        if (magic != WAL_MAGIC) return error.CorruptWal;
        return .{
            .magic = magic,
            .op = std.mem.readInt(u16, in[4..6], .little),
            .flags = std.mem.readInt(u16, in[6..8], .little),
            .lsn = std.mem.readInt(u64, in[8..16], .little),
            .payload_len = std.mem.readInt(u32, in[16..20], .little),
        };
    }
};

pub fn rowBytesFor(dtype: DType, scale_mode: ScaleMode, dim: u16, k: u16) Error!u16 {
    const scale_sz: usize = if (scale_mode == .per_row_f32_scale) 4 else 0;
    const body: usize = switch (dtype) {
        .f32 => @as(usize, dim) * 4,
        .f16 => @as(usize, dim) * 2,
        .i8 => @as(usize, dim),
        .bin1 => (@as(usize, dim) + 7) / 8,
        .sparse_u16u8 => @as(usize, k) * 3,
    };
    const total = scale_sz + body;
    if (total == 0 or total > std.math.maxInt(u16)) return error.InvalidArg;
    return @intCast(total);
}

comptime {
    if (@sizeOf(SlabHeader) != 128) @compileError("SlabHeader must be 128 B");
    if (@offsetOf(SlabHeader, "header_crc32c") != 124) @compileError("SlabHeader CRC offset != 124");
    if (@offsetOf(SlabHeader, "count") != 64) @compileError("SlabHeader count offset != 64");
    if (@sizeOf(MetaSlot) != 64) @compileError("MetaSlot must be 64 B");
    if (@offsetOf(MetaSlot, "depth") != 62) @compileError("MetaSlot depth offset != 62");
    if (@sizeOf(HierarchySlot) != 64) @compileError("HierarchySlot must be 64 B");
    if (@sizeOf(KSparseRow64) != 196) @compileError("KSparseRow64 must be 196 B");
    if (@sizeOf(KSparseRow32) != 100) @compileError("KSparseRow32 must be 100 B");
}
