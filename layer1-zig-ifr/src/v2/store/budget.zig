//! Atomic actual requested-allocation budget, including indexes and held views.
const std = @import("std");
const Allocator = std.mem.Allocator;
const Alignment = std.mem.Alignment;
pub const maximum_bytes = 1024 * 1024 * 1024;
pub const Budget = struct {
    parent: Allocator,
    limit: usize,
    used: std.atomic.Value(usize),
    references: std.atomic.Value(usize) = .init(1),
    held_views: std.atomic.Value(usize) = .init(0),
    allocation_denials: std.atomic.Value(u64) = .init(0),
    last_failure_capacity: std.atomic.Value(bool) = .init(false),
    pub const create = createBudget;
    pub const allocator = implAllocator;
    pub const retain = implRetain;
    pub const release = implRelease;
    pub const classify = classifyFailure;
    pub const beginPreparation = resetFailure;
};

fn createBudget(a: Allocator, limit: usize) !*Budget {
    if (limit < @sizeOf(Budget) or limit > maximum_bytes) return error.InvalidCapacity;
    const self = try a.create(Budget);
    self.* = .{ .parent = a, .limit = limit, .used = .init(@sizeOf(Budget)) };
    return self;
}

fn implAllocator(self: *Budget) Allocator {
    return .{ .ptr = self, .vtable = &.{ .alloc = allocate, .resize = resize, .remap = remap, .free = free } };
}

fn implRetain(self: *Budget) void {
    _ = self.references.fetchAdd(1, .monotonic);
}

fn implRelease(self: *Budget) void {
    if (self.references.fetchSub(1, .acq_rel) != 1) return;
    std.debug.assert(self.used.load(.acquire) == @sizeOf(Budget));
    self.parent.destroy(self);
}

fn reserve(self: *Budget, count: usize) bool {
    var used = self.used.load(.monotonic);
    while (true) {
        if (count > self.limit - used) {
            reject(self);
            return false;
        }
        used = self.used.cmpxchgWeak(used, used + count, .acq_rel, .monotonic) orelse return true;
    }
}

fn reject(self: *Budget) void {
    self.last_failure_capacity.store(true, .release);
    var count = self.allocation_denials.load(.monotonic);
    while (count != std.math.maxInt(u64)) {
        count = self.allocation_denials.cmpxchgWeak(count, count + 1, .acq_rel, .monotonic) orelse return;
    }
}

fn resetFailure(self: *Budget) void {
    self.last_failure_capacity.store(false, .release);
}

fn classifyFailure(self: *Budget, err: anyerror) anyerror {
    if (err == error.OutOfMemory and self.last_failure_capacity.load(.acquire)) return error.Capacity;
    return err;
}

fn allocate(ctx: *anyopaque, size: usize, alignment: Alignment, ra: usize) ?[*]u8 {
    const self: *Budget = @ptrCast(@alignCast(ctx));
    if (!reserve(self, size)) return null;
    return self.parent.rawAlloc(size, alignment, ra) orelse {
        resetFailure(self);
        _ = self.used.fetchSub(size, .release);
        return null;
    };
}

fn resize(ctx: *anyopaque, memory: []u8, alignment: Alignment, size: usize, ra: usize) bool {
    const self: *Budget = @ptrCast(@alignCast(ctx));
    const growth = size -| memory.len;
    if (!reserve(self, growth)) return false;
    if (!self.parent.rawResize(memory, alignment, size, ra)) {
        resetFailure(self);
        _ = self.used.fetchSub(growth, .release);
        return false;
    }
    _ = self.used.fetchSub(memory.len -| size, .release);
    return true;
}

fn remap(ctx: *anyopaque, memory: []u8, alignment: Alignment, size: usize, ra: usize) ?[*]u8 {
    const self: *Budget = @ptrCast(@alignCast(ctx));
    const growth = size -| memory.len;
    if (!reserve(self, growth)) return null;
    const ptr = self.parent.rawRemap(memory, alignment, size, ra) orelse {
        resetFailure(self);
        _ = self.used.fetchSub(growth, .release);
        return null;
    };
    _ = self.used.fetchSub(memory.len -| size, .release);
    return ptr;
}

fn free(ctx: *anyopaque, memory: []u8, alignment: Alignment, ra: usize) void {
    const self: *Budget = @ptrCast(@alignCast(ctx));
    self.parent.rawFree(memory, alignment, ra);
    _ = self.used.fetchSub(memory.len, .release);
}
