// Package intent implements the frozen MFN-CI2 normalized intent encoding.
// Callers must use typed/default-normalized payloads, not raw request maps.
package intent

import (
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"errors"
	"math"
	"sort"
	"strconv"
	"strings"
	"unicode/utf8"
)

const MaxBytes = 10 * 1024 * 1024

var ErrInvalid = errors.New("invalid or oversized canonical intent")

type encoder struct{ bytes []byte }

func Encode(value any) ([]byte, error) {
	e := encoder{bytes: []byte("MFN-CI2\x00")}
	if err := e.value(value, 0); err != nil {
		return nil, err
	}
	return e.bytes, nil
}

func Hash(value any) ([32]byte, error) {
	bytes, err := Encode(value)
	if err != nil {
		return [32]byte{}, err
	}
	return sha256.Sum256(bytes), nil
}

func (e *encoder) emit(bytes ...byte) error {
	if len(bytes) > MaxBytes-len(e.bytes) {
		return ErrInvalid
	}
	e.bytes = append(e.bytes, bytes...)
	return nil
}

func (e *encoder) header(tag byte, length int) error {
	if length < 0 || uint64(length) > math.MaxUint32 {
		return ErrInvalid
	}
	var bytes [5]byte
	bytes[0] = tag
	binary.BigEndian.PutUint32(bytes[1:], uint32(length))
	return e.emit(bytes[:]...)
}

func (e *encoder) number(tag byte, value uint64) error {
	var bytes [9]byte
	bytes[0] = tag
	binary.BigEndian.PutUint64(bytes[1:], value)
	return e.emit(bytes[:]...)
}

func (e *encoder) integer(value int64) error {
	if value >= 0 {
		return e.number(4, uint64(value))
	}
	return e.number(3, uint64(value))
}

func (e *encoder) floating(value float64) error {
	if math.IsNaN(value) || math.IsInf(value, 0) {
		return ErrInvalid
	}
	return e.number(5, math.Float64bits(value))
}

func (e *encoder) string(value string) error {
	if !utf8.ValidString(value) {
		return ErrInvalid
	}
	if err := e.header(6, len(value)); err != nil {
		return err
	}
	return e.emit([]byte(value)...)
}

func (e *encoder) jsonNumber(value json.Number) error {
	text := string(value)
	if strings.ContainsAny(text, ".eE") {
		parsed, err := strconv.ParseFloat(text, 64)
		if err != nil {
			return ErrInvalid
		}
		return e.floating(parsed)
	}
	if strings.HasPrefix(text, "-") {
		parsed, err := strconv.ParseInt(text, 10, 64)
		if err != nil {
			return ErrInvalid
		}
		return e.integer(parsed)
	}
	parsed, err := strconv.ParseUint(text, 10, 64)
	if err != nil {
		return ErrInvalid
	}
	return e.number(4, parsed)
}

func (e *encoder) value(value any, depth int) error {
	if depth > 32 {
		return ErrInvalid
	}
	switch value := value.(type) {
	case nil:
		return e.emit(0)
	case bool:
		if value {
			return e.emit(2)
		}
		return e.emit(1)
	case string:
		return e.string(value)
	case int:
		return e.integer(int64(value))
	case int64:
		return e.integer(value)
	case uint64:
		return e.number(4, value)
	case float32:
		return e.floating(float64(value))
	case float64:
		return e.floating(value)
	case json.Number:
		return e.jsonNumber(value)
	case []any:
		return e.array(value, depth)
	case map[string]any:
		return e.object(value, depth)
	default:
		return ErrInvalid
	}
}

func (e *encoder) array(values []any, depth int) error {
	if err := e.header(7, len(values)); err != nil {
		return err
	}
	for _, value := range values {
		if err := e.value(value, depth+1); err != nil {
			return err
		}
	}
	return nil
}

func (e *encoder) object(values map[string]any, depth int) error {
	if err := e.header(8, len(values)); err != nil {
		return err
	}
	keys := make([]string, 0, len(values))
	for key := range values {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	for _, key := range keys {
		if err := e.string(key); err != nil {
			return err
		}
		if err := e.value(values[key], depth+1); err != nil {
			return err
		}
	}
	return nil
}
