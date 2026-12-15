//! Unit tests for hybrid identifier and word tokenization.
const std = @import("std");
const t = std.testing;
const tok = @import("tokenize.zig");

fn findTerm(docs: tok.DocTokens, needle: []const u8) ?tok.TermCount {
    for (docs.terms) |item| if (std.mem.eql(u8, item.term, needle)) return item;
    return null;
}

fn expectHas(docs: tok.DocTokens, needle: []const u8, tf: u16, is_id: bool) !void {
    const found = findTerm(docs, needle) orelse return error.TestExpectedEqual;
    try t.expectEqual(tf, found.tf);
    try t.expectEqual(is_id, found.is_id);
}

test "stopwords are strictly sorted and omit common code extensions" {
    for (1..tok.stopwords.len) |i| {
        try t.expectEqual(std.math.Order.lt, std.mem.order(u8, tok.stopwords[i - 1], tok.stopwords[i]));
    }
    try t.expect(tok.isStopword("the"));
    try t.expect(tok.isStopword("with"));
    for ([_][]const u8{ "rs", "go", "py", "ts", "js", "md", "sh", "zig", "get", "put", "key" }) |keep| {
        try t.expect(!tok.isStopword(keep));
    }
}

test "paths and filenames emit id tokens alongside word sub-tokens" {
    const text = "Inspect `src/v2/turn_union.rs:42` and (tests/bench/locomo_v2.py), plus turn_union.rs and Cargo.toml.";
    const docs = try tok.collect(t.allocator, text);
    defer docs.deinit(t.allocator);
    try expectHas(docs, "id:src/v2/turn_union.rs", 1, true);
    try expectHas(docs, "id:tests/bench/locomo_v2.py", 1, true);
    try expectHas(docs, "id:turn_union.rs", 1, true);
    try expectHas(docs, "id:cargo.toml", 1, true);
    try expectHas(docs, "turn", 2, false);
    try expectHas(docs, "union", 2, false);
    try expectHas(docs, "rs", 2, false);
    try expectHas(docs, "locomo", 1, false);
    try expectHas(docs, "v2", 2, false);
    try expectHas(docs, "42", 1, false);
    try t.expect(findTerm(docs, "and") == null);
}

test "hex digests, dotted names, scoped symbols, snake_case, and CamelCase" {
    const text = "commit 9f86d08 deadbeef 12345678 a.b.c a.b a..c foo::bar turn_union a_b CamelCaseHandler camelCase";
    const docs = try tok.collect(t.allocator, text);
    defer docs.deinit(t.allocator);
    try expectHas(docs, "id:9f86d08", 1, true);
    try expectHas(docs, "id:a.b.c", 1, true);
    try expectHas(docs, "id:foo::bar", 1, true);
    try expectHas(docs, "id:turn_union", 1, true);
    try expectHas(docs, "id:camelcasehandler", 1, true);
    try expectHas(docs, "camel", 2, false);
    try expectHas(docs, "case", 2, false);
    try expectHas(docs, "handler", 1, false);
    for ([_][]const u8{ "id:deadbeef", "id:12345678", "id:a.b", "id:a..c", "id:a_b", "id:camelcase" }) |absent| {
        try t.expect(findTerm(docs, absent) == null);
    }
}

test "alphanumeric code keys accept code patterns and reject ordinals and years" {
    const text = "E1.4 B2.8 HTTP-404 v2-turn sha256 utf8 gpt4 lmdb b28 1st 2nd 3rd 10x 2023";
    const docs = try tok.collect(t.allocator, text);
    defer docs.deinit(t.allocator);
    for ([_][]const u8{ "id:e1.4", "id:b2.8", "id:http-404", "id:v2-turn", "id:sha256", "id:utf8", "id:gpt4" }) |present| {
        try expectHas(docs, present, 1, true);
    }
    for ([_][]const u8{ "id:lmdb", "id:b28", "id:1st", "id:2nd", "id:3rd", "id:10x", "id:2023" }) |absent| {
        try t.expect(findTerm(docs, absent) == null);
    }
    try expectHas(docs, "lmdb", 1, false);
    try expectHas(docs, "2023", 1, false);
}

test "acronym CamelCase splitting, tf accumulation, and doc_len exclude id tokens" {
    const docs = try tok.collect(t.allocator, "XMLHttpRequest HTTPServer turn_union.rs turn turn");
    defer docs.deinit(t.allocator);
    try expectHas(docs, "id:xmlhttprequest", 1, true);
    try expectHas(docs, "id:turn_union.rs", 1, true);
    try expectHas(docs, "xml", 1, false);
    try expectHas(docs, "http", 2, false);
    try expectHas(docs, "request", 1, false);
    try expectHas(docs, "server", 1, false);
    try expectHas(docs, "turn", 3, false);
    try expectHas(docs, "union", 1, false);
    try expectHas(docs, "rs", 1, false);
    // 10 regular words total; id tokens do not increment doc_len.
    try t.expectEqual(@as(u32, 10), docs.doc_len);
}

test "edge inputs terminate cleanly and skip overlong raw identifiers" {
    const empty = try tok.collect(t.allocator, "   --- ... ::: !!!   ");
    defer empty.deinit(t.allocator);
    try t.expectEqual(@as(usize, 0), empty.terms.len);
    try t.expectEqual(@as(u32, 0), empty.doc_len);

    var long_buf: [200]u8 = @splat('a');
    long_buf[50] = '_';
    const long_docs = try tok.collect(t.allocator, &long_buf);
    defer long_docs.deinit(t.allocator);
    try t.expectEqual(@as(u32, 1), long_docs.doc_len);
    try t.expectEqual(@as(usize, 1), long_docs.terms.len);
    try t.expect(!long_docs.terms[0].is_id);
}

test "ascii suffix normalization folds inflections without mutating stopwords, digits, or id tokens" {
    const pairs = [_][2][]const u8{
        .{ "kits", "kit" },           .{ "projects", "project" },  .{ "plants", "plant" },
        .{ "graduate", "graduat" },   .{ "graduates", "graduat" }, .{ "graduated", "graduat" },
        .{ "graduating", "graduat" }, .{ "update", "updat" },      .{ "updates", "updat" },
        .{ "updated", "updat" },      .{ "updating", "updat" },    .{ "camping", "camp" },
        .{ "visited", "visit" },      .{ "charities", "charity" }, .{ "carried", "carry" },
        .{ "running", "run" },        .{ "stopped", "stop" },      .{ "added", "add" },
        .{ "falling", "fall" },       .{ "boxes", "box" },         .{ "matches", "match" },
        .{ "dishes", "dish" },        .{ "buses", "bus" },         .{ "buzzes", "buzz" },
        .{ "class", "class" },        .{ "status", "status" },     .{ "basis", "basis" },
        .{ "degree", "degree" },      .{ "movie", "movie" },       .{ "store", "store" },
        .{ "code", "code" },          .{ "file", "file" },         .{ "v2s", "v2s" },
    };
    var buf: [tok.buf_len]u8 = undefined;
    for (pairs) |pair| try t.expectEqualStrings(pair[1], tok.normalizeWord(&buf, pair[0]));
    const docs = try tok.collect(t.allocator, "was this does being before where these foo_bars.rs kits kit degree");
    defer docs.deinit(t.allocator);
    try expectHas(docs, "id:foo_bars.rs", 1, true);
    try expectHas(docs, "kit", 2, false);
    try expectHas(docs, "degree", 1, false);
    for ([_][]const u8{ "was", "thi", "this", "doe", "does", "be", "being", "befor", "before", "where", "these", "kits" }) |absent| {
        try t.expect(findTerm(docs, absent) == null);
    }
}
