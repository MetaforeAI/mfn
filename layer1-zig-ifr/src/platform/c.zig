//! Linux libc boundary for Zig 0.16. No dependency on removed std.net APIs.
pub const c = @cImport({
    @cDefine("_GNU_SOURCE", "1");
    // Header translation only: fortified inline C wrappers cannot be translated
    // by Zig. Actual C dependencies retain their own hardening build flags.
    @cUndef("_FORTIFY_SOURCE");
    @cDefine("_FORTIFY_SOURCE", "0");
    @cInclude("errno.h");
    @cInclude("fcntl.h");
    @cInclude("dirent.h");
    @cInclude("poll.h");
    @cInclude("signal.h");
    @cInclude("stdlib.h");
    @cInclude("stdio.h");
    @cInclude("arpa/inet.h");
    @cInclude("sys/file.h");
    @cInclude("sys/random.h");
    @cInclude("sys/stat.h");
    @cInclude("pthread.h");
    @cInclude("sys/socket.h");
    @cInclude("sys/un.h");
    @cInclude("time.h");
    @cInclude("unistd.h");
});
