const std = @import("std");

pub fn build(b: *std.Build) void {
    const target = b.standardTargetOptions(.{});
    if (target.result.os.tag != .linux) @panic("Canonical native IFR currently requires Linux and system LMDB; other targets are unqualified");
    const optimize = b.standardOptimizeOption(.{});
    for ([_][2][]const u8{
        .{ "ifr_nearest_benchmark", "src/nearest_benchmark.zig" },
        .{ "ifr_socket_server", "src/socket_main.zig" },
        .{ "ifr_socket_client_test", "src/socket_client_test.zig" },
    }) |entry| {
        const executable = addExecutable(b, entry[0], entry[1], target, optimize);
        addRunStep(b, executable);
    }
    addUnitTests(b, target, optimize);
}

fn addExecutable(b: *std.Build, name: []const u8, source: []const u8, target: std.Build.ResolvedTarget, optimize: std.builtin.OptimizeMode) *std.Build.Step.Compile {
    const executable = b.addExecutable(.{
        .name = name,
        .root_module = b.createModule(.{
            .root_source_file = b.path(source),
            .link_libc = true,
            .target = target,
            .optimize = optimize,
        }),
    });
    storageDependencies(executable.root_module);
    if (!std.mem.eql(u8, name, "ifr_nearest_benchmark")) b.installArtifact(executable);
    return executable;
}

fn addRunStep(b: *std.Build, executable: *std.Build.Step.Compile) void {
    const step_name = if (std.mem.eql(u8, executable.name, "ifr_nearest_benchmark")) "nearest-benchmark" else if (std.mem.eql(u8, executable.name, "ifr_socket_server")) "server" else if (std.mem.eql(u8, executable.name, "ifr_socket_client_test")) "client-test" else return;
    const run = b.addRunArtifact(executable);
    b.step(step_name, "Run IFR component executable (not whole-engine qualification)").dependOn(&run.step);
}

fn addUnitTests(b: *std.Build, target: std.Build.ResolvedTarget, optimize: std.builtin.OptimizeMode) void {
    const tests = b.addTest(.{
        .root_module = b.createModule(.{
            .root_source_file = b.path("src/test.zig"),
            .target = target,
            .optimize = optimize,
            .link_libc = true,
        }),
    });
    storageDependencies(tests.root_module);
    const run = b.addRunArtifact(tests);
    if (b.option([]const u8, "test-scratch", "External working directory for test temporary files")) |scratch| {
        run.setCwd(.{ .cwd_relative = scratch });
    }
    b.step("test", "Execute IFR unit tests").dependOn(&run.step);
}

fn storageDependencies(module: *std.Build.Module) void {
    module.addSystemIncludePath(.{ .cwd_relative = "/usr/include" });
    module.linkSystemLibrary("lmdb", .{});
}
