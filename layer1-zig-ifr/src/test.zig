//! Executing canonical v2 owner tests; not whole-engine QA.

test {
    _ = @import("v2/intent_test.zig");
    _ = @import("v2/limits_test.zig");
    _ = @import("v2/record_test.zig");
    _ = @import("v2/protocol/request_test.zig");
    _ = @import("v2/protocol/bounds_test.zig");
    _ = @import("v2/store/state_test.zig");
    _ = @import("v2/store/canonical_test.zig");
    _ = @import("v2/store/footprint_test.zig");
    _ = @import("v2/protocol/clone.zig");
    _ = @import("v2/store/concurrency_test.zig");
    _ = @import("v2/store/resolve_test.zig");
    _ = @import("v2/store/nearest_test.zig");
    _ = @import("v2/store/vector_index_test.zig");
    _ = @import("v2/store/context_index_test.zig");
    _ = @import("v2/store/tokenize_test.zig");
    _ = @import("v2/store/lexical_test.zig");
    _ = @import("v2/owner/durable_test.zig");
    _ = @import("v2/owner/stored_test.zig");
    _ = @import("v2/owner/compressed_test.zig");
    _ = @import("v2/owner/compressed_faults_test.zig");
    _ = @import("v2/owner/checkpoint_test.zig");
    _ = @import("v2/owner/checkpoint_build_test.zig");
    _ = @import("v2/owner/orphans_test.zig");
    _ = @import("v2/owner/operational_test.zig");
    _ = @import("v2/owner/peek_test.zig");
    _ = @import("v2/owner/nearest_test.zig");
    _ = @import("v2/owner/expiry_test.zig");
    _ = @import("v2/owner/experience_test.zig");
    _ = @import("v2/owner/experience_replicate_test.zig");
    _ = @import("v2/owner/zone_test.zig");
    _ = @import("v2/runtime/cors.zig");
}
