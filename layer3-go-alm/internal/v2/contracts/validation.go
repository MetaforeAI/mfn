package contracts

import (
	"math"
	"strconv"
	"unicode"
	"unicode/utf8"
)

// ID is a MemoryId: a canonical positive decimal u64 string.
func ID(text string) bool {
	_, ok := positive(text)
	return ok
}

func positive(text string) (uint64, bool) {
	value, err := strconv.ParseUint(text, 10, 64)
	return value, err == nil && value != 0 && strconv.FormatUint(value, 10) == text
}

// Identifier is 1..128 UTF-8 bytes with no control characters.
func Identifier(text string) bool {
	if text == "" || len(text) > 128 || !utf8.ValidString(text) {
		return false
	}
	for _, part := range text {
		if unicode.IsControl(part) {
			return false
		}
	}
	return true
}

func PoolID(text string) bool {
	if len(text) == 0 || len(text) > 64 {
		return false
	}
	for index, part := range []byte(text) {
		if part >= 'a' && part <= 'z' || part >= '0' && part <= '9' {
			continue
		}
		if index == 0 || part != '_' && part != '-' {
			return false
		}
	}
	return true
}

// unitInterval admits (0, 1].
func unitInterval(value float64) bool { return !math.IsNaN(value) && value > 0 && value <= 1 }

func member(text string, values ...string) bool {
	for _, value := range values {
		if value == text {
			return true
		}
	}
	return false
}
