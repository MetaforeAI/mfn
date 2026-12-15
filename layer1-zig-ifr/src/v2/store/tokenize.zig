//! Hybrid identifier and regular-word tokenizer for derived lexical recall.
const std = @import("std");

pub const id_prefix = "id:";
pub const max_term_len: usize = 128;
pub const buf_len: usize = max_term_len + id_prefix.len;

pub const Token = struct {
    text: []const u8,
    is_id: bool,
};

pub const TermCount = struct {
    term: []u8,
    tf: u16,
    is_id: bool,
};

pub const DocTokens = struct {
    terms: []TermCount,
    doc_len: u32,

    pub fn deinit(self: DocTokens, a: std.mem.Allocator) void {
        for (self.terms) |item| a.free(item.term);
        a.free(self.terms);
    }
};

pub const Iterator = struct {
    text: []const u8,
    pos: usize = 0,
    pending_run: []const u8 = &.{},
    run_pos: usize = 0,

    pub fn init(text: []const u8) Iterator {
        return .{ .text = text };
    }

    pub const next = nextToken;
};

const extensions = [_][]const u8{
    ".c",  ".cpp", ".csv", ".go",  ".h",    ".js", ".json", ".jsonl", ".log", ".md",
    ".py", ".rs",  ".sh",  ".sql", ".toml", ".ts", ".txt",  ".yaml",  ".yml", ".zig",
};

pub const stopwords = [_][]const u8{
    "about",   "above",  "after", "again", "against", "all",     "also", "am",     "an",    "and",
    "any",     "are",    "as",    "at",    "be",      "because", "been", "before", "being", "below",
    "between", "both",   "but",   "by",    "can",     "could",   "did",  "do",     "does",  "doing",
    "down",    "during", "each",  "few",   "for",     "from",    "had",  "has",    "have",  "having",
    "he",      "her",    "here",  "him",   "his",     "how",     "if",   "in",     "into",  "is",
    "it",      "its",    "just",  "me",    "more",    "most",    "my",   "no",     "nor",   "not",
    "now",     "of",     "off",   "on",    "once",    "only",    "or",   "other",  "our",   "out",
    "over",    "own",    "same",  "she",   "should",  "so",      "some", "such",   "than",  "that",
    "the",     "their",  "them",  "then",  "there",   "these",   "they", "this",   "those", "through",
    "to",      "too",    "under", "until", "up",      "very",    "was",  "we",     "were",  "what",
    "when",    "where",  "which", "while", "who",     "whom",    "why",  "will",   "with",  "would",
    "you",     "your",
};

pub fn isIdTerm(term: []const u8) bool {
    return std.mem.startsWith(u8, term, id_prefix);
}

pub fn isStopword(word: []const u8) bool {
    return std.sort.binarySearch([]const u8, &stopwords, word, orderStr) != null;
}

pub fn collect(a: std.mem.Allocator, text: []const u8) !DocTokens {
    var map: std.StringHashMapUnmanaged(u16) = .empty;
    var moved = false;
    errdefer if (!moved) freeMap(a, &map);
    var it = Iterator.init(text);
    var buf: [buf_len]u8 = undefined;
    var doc_len: u32 = 0;
    while (it.next(&buf)) |tok| {
        if (!tok.is_id) doc_len +|= 1;
        try bumpTerm(a, &map, tok.text);
    }
    const terms = try a.alloc(TermCount, map.count());
    moved = true;
    var idx: usize = 0;
    var entries = map.iterator();
    while (entries.next()) |entry| {
        terms[idx] = .{
            .term = @constCast(entry.key_ptr.*),
            .tf = entry.value_ptr.*,
            .is_id = isIdTerm(entry.key_ptr.*),
        };
        idx += 1;
    }
    map.deinit(a);
    return .{ .terms = terms, .doc_len = doc_len };
}

fn freeMap(a: std.mem.Allocator, map: *std.StringHashMapUnmanaged(u16)) void {
    var keys = map.keyIterator();
    while (keys.next()) |k| a.free(k.*);
    map.deinit(a);
}

fn bumpTerm(a: std.mem.Allocator, map: *std.StringHashMapUnmanaged(u16), text: []const u8) !void {
    if (map.getPtr(text)) |slot| {
        slot.* +|= 1;
        return;
    }
    const owned = try a.dupe(u8, text);
    errdefer a.free(owned);
    try map.put(a, owned, 1);
}

fn nextToken(self: *Iterator, buf: *[buf_len]u8) ?Token {
    while (true) {
        if (self.run_pos < self.pending_run.len) {
            if (nextWord(self, buf)) |tok| return tok;
        }
        const raw = nextRaw(self) orelse return null;
        self.pending_run = raw;
        self.run_pos = 0;
        if (raw.len <= max_term_len and isStructuredId(raw)) {
            return .{ .text = writeId(buf, raw), .is_id = true };
        }
    }
}

fn nextRaw(self: *Iterator) ?[]const u8 {
    while (self.pos < self.text.len) {
        while (self.pos < self.text.len and !isRawChar(self.text, self.pos)) : (self.pos += 1) {}
        if (self.pos >= self.text.len) return null;
        const start = self.pos;
        while (self.pos < self.text.len and isRawChar(self.text, self.pos)) : (self.pos += 1) {}
        const trimmed = trimNonAlnum(self.text[start..self.pos]);
        if (trimmed.len > 0) return trimmed;
    }
    return null;
}

fn nextWord(self: *Iterator, buf: *[buf_len]u8) ?Token {
    const run = self.pending_run;
    while (self.run_pos < run.len) {
        while (self.run_pos < run.len and !std.ascii.isAlphanumeric(run[self.run_pos])) : (self.run_pos += 1) {}
        if (self.run_pos >= run.len) return null;
        const start = self.run_pos;
        self.run_pos = scanWordEnd(run, start);
        const word = run[start..self.run_pos];
        if (word.len < 2 or word.len > max_term_len) continue;
        const lowered = writeLower(buf, word);
        if (!isStopword(lowered)) return .{ .text = normalizeWord(buf, lowered), .is_id = false };
    }
    return null;
}

fn scanWordEnd(run: []const u8, start: usize) usize {
    var end = start + 1;
    while (end < run.len and std.ascii.isAlphanumeric(run[end])) : (end += 1) {
        if (isCamelBoundary(run, end)) break;
    }
    return end;
}

fn isCamelBoundary(run: []const u8, idx: usize) bool {
    const prev = run[idx - 1];
    const cur = run[idx];
    if (std.ascii.isLower(prev) and std.ascii.isUpper(cur)) return true;
    return std.ascii.isUpper(prev) and std.ascii.isUpper(cur) and
        idx + 1 < run.len and std.ascii.isLower(run[idx + 1]);
}

fn isRawChar(text: []const u8, idx: usize) bool {
    const c = text[idx];
    if (std.ascii.isAlphanumeric(c)) return true;
    if (c == '/' or c == '.' or c == '_' or c == '-') return true;
    if (c != ':') return false;
    const prev_colon = idx > 0 and text[idx - 1] == ':';
    const next_colon = idx + 1 < text.len and text[idx + 1] == ':';
    return prev_colon or next_colon;
}

fn trimNonAlnum(raw: []const u8) []const u8 {
    var start: usize = 0;
    while (start < raw.len and !std.ascii.isAlphanumeric(raw[start])) : (start += 1) {}
    var end: usize = raw.len;
    while (end > start and !std.ascii.isAlphanumeric(raw[end - 1])) : (end -= 1) {}
    return raw[start..end];
}

fn writeLower(buf: *[buf_len]u8, src: []const u8) []const u8 {
    for (src, 0..) |c, i| buf[i] = std.ascii.toLower(c);
    return buf[0..src.len];
}

pub fn normalizeWord(buf: *[buf_len]u8, lowered: []const u8) []const u8 {
    if (lowered.len < 4 or lowered.len > buf_len or !isAsciiLowerAlpha(lowered)) return lowered;
    if (lowered.ptr != @as([*]const u8, buf)) @memcpy(buf[0..lowered.len], lowered);
    var len = stripSuffix(buf, lowered.len);
    if (len >= 6 and buf[len - 1] == 'e' and !isAsciiVowel(buf[len - 2])) len -= 1;
    return buf[0..len];
}

fn stripSuffix(buf: *[buf_len]u8, len: usize) usize {
    const s = buf[0..len];
    if (len >= 5 and (std.mem.endsWith(u8, s, "ies") or std.mem.endsWith(u8, s, "ied"))) {
        buf[len - 3] = 'y';
        return len - 2;
    }
    if (len >= 6 and std.mem.endsWith(u8, s, "ing")) return trimDoubleConsonant(buf, len - 3);
    if (len >= 5 and std.mem.endsWith(u8, s, "ed")) return trimDoubleConsonant(buf, len - 2);
    if (len >= 5 and std.mem.endsWith(u8, s, "es") and isSibilantBeforeEs(s)) return len - 2;
    if (len >= 4 and s[len - 1] == 's' and !keepTrailingS(s)) return len - 1;
    return len;
}

fn trimDoubleConsonant(buf: *const [buf_len]u8, len: usize) usize {
    if (len < 4 or buf[len - 1] != buf[len - 2]) return len;
    return if (isDoubledConsonant(buf[len - 1])) len - 1 else len;
}

fn isDoubledConsonant(c: u8) bool {
    return switch (c) {
        'b', 'd', 'g', 'm', 'n', 'p', 'r', 't' => true,
        else => false,
    };
}

fn isSibilantBeforeEs(s: []const u8) bool {
    const prev = s[s.len - 3];
    if (prev == 's' or prev == 'x' or prev == 'z') return true;
    return prev == 'h' and (s[s.len - 4] == 'c' or s[s.len - 4] == 's');
}

fn keepTrailingS(s: []const u8) bool {
    const prev = s[s.len - 2];
    return prev == 's' or prev == 'u' or prev == 'i';
}

fn isAsciiLowerAlpha(s: []const u8) bool {
    for (s) |c| if (c < 'a' or c > 'z') return false;
    return true;
}

fn isAsciiVowel(c: u8) bool {
    return switch (c) {
        'a', 'e', 'i', 'o', 'u' => true,
        else => false,
    };
}

fn writeId(buf: *[buf_len]u8, raw: []const u8) []const u8 {
    @memcpy(buf[0..id_prefix.len], id_prefix);
    for (raw, 0..) |c, i| buf[id_prefix.len + i] = std.ascii.toLower(c);
    return buf[0 .. id_prefix.len + raw.len];
}

pub fn isStructuredId(raw: []const u8) bool {
    if (raw.len < 2) return false;
    return isPath(raw) or hasKnownExt(raw) or isHexDigest(raw) or
        hasDotSegments(raw) or hasScopedColon(raw) or isSnakeCase(raw) or
        isCamelCaseId(raw) or isAlnumCodeKey(raw);
}

fn isPath(raw: []const u8) bool {
    if (raw.len < 3) return false;
    for (1..raw.len - 1) |i| {
        if (raw[i] == '/' and std.ascii.isAlphanumeric(raw[i - 1]) and std.ascii.isAlphanumeric(raw[i + 1])) return true;
    }
    return false;
}

fn hasKnownExt(raw: []const u8) bool {
    const dot = std.mem.lastIndexOfScalar(u8, raw, '.') orelse return false;
    if (dot == 0 or raw[dot - 1] == '.') return false;
    const ext = raw[dot..];
    if (ext.len > 6) return false;
    var lowered: [6]u8 = undefined;
    for (ext, 0..) |c, i| lowered[i] = std.ascii.toLower(c);
    return std.sort.binarySearch([]const u8, &extensions, lowered[0..ext.len], orderStr) != null;
}

fn stripHexPrefix(raw: []const u8) []const u8 {
    if (raw.len >= 9 and raw[0] == '0' and (raw[1] == 'x' or raw[1] == 'X')) return raw[2..];
    return raw;
}

fn isHexDigest(raw: []const u8) bool {
    const s = stripHexPrefix(raw);
    if (s.len < 7) return false;
    var has_digit = false;
    var has_hex_alpha = false;
    for (s) |c| {
        if (std.ascii.isDigit(c)) {
            has_digit = true;
            continue;
        }
        if ((c >= 'a' and c <= 'f') or (c >= 'A' and c <= 'F')) {
            has_hex_alpha = true;
            continue;
        }
        return false;
    }
    return has_digit and has_hex_alpha;
}

fn hasDotSegments(raw: []const u8) bool {
    var dots: usize = 0;
    var seg_alnum = false;
    for (raw) |c| {
        if (c == '.') {
            if (!seg_alnum) return false;
            dots += 1;
            seg_alnum = false;
            continue;
        }
        if (std.ascii.isAlphanumeric(c)) {
            seg_alnum = true;
            continue;
        }
        if (c != '_' and c != '-') return false;
    }
    return dots >= 2 and seg_alnum;
}

fn hasScopedColon(raw: []const u8) bool {
    if (raw.len < 4) return false;
    for (1..raw.len - 2) |i| {
        if (raw[i] == ':' and raw[i + 1] == ':' and isScopeNeighbor(raw[i - 1]) and isScopeNeighbor(raw[i + 2])) return true;
    }
    return false;
}

fn isScopeNeighbor(c: u8) bool {
    return std.ascii.isAlphanumeric(c) or c == '_';
}

fn isSnakeCase(raw: []const u8) bool {
    if (raw.len < 4) return false;
    for (1..raw.len - 1) |i| {
        if (raw[i] == '_' and std.ascii.isAlphanumeric(raw[i - 1]) and std.ascii.isAlphanumeric(raw[i + 1])) return true;
    }
    return false;
}

fn isCamelCaseId(raw: []const u8) bool {
    if (raw.len < 10) return false;
    var has_transition = false;
    for (raw, 0..) |c, i| {
        if (!std.ascii.isAlphanumeric(c)) return false;
        if (i > 0 and std.ascii.isLower(raw[i - 1]) and std.ascii.isUpper(c)) has_transition = true;
    }
    return has_transition;
}

fn isAlnumCodeKey(raw: []const u8) bool {
    var has_alpha = false;
    var has_digit = false;
    var has_sep = false;
    for (raw) |c| {
        if (std.ascii.isAlphabetic(c)) has_alpha = true;
        if (std.ascii.isDigit(c)) has_digit = true;
        if (c == '.' or c == '-' or c == '_') has_sep = true;
    }
    if (!has_alpha or !has_digit) return false;
    return has_sep or (raw.len >= 4 and std.ascii.isAlphabetic(raw[0]));
}

fn orderStr(target: []const u8, candidate: []const u8) std.math.Order {
    return std.mem.order(u8, target, candidate);
}
