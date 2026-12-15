// Package jsonx implements the common bounded, duplicate-safe JSON boundary.
package jsonx

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"reflect"
	"unicode/utf8"
)

const MaxBytes = 10 * 1024 * 1024

var ErrInvalid = errors.New("invalid, ambiguous or oversized JSON")

func Decode(body []byte, target any, complete bool) error {
	if len(body) == 0 || len(body) > MaxBytes || !utf8.Valid(body) || !escapes(body) {
		return ErrInvalid
	}
	decoder := json.NewDecoder(bytes.NewReader(body))
	decoder.UseNumber()
	if err := (&scanner{}).value(decoder, 0); err != nil {
		return ErrInvalid
	}
	if _, err := decoder.Token(); err != io.EOF {
		return ErrInvalid
	}
	if err := fields(body, reflect.TypeOf(target).Elem(), complete); err != nil {
		return ErrInvalid
	}
	decoder = json.NewDecoder(bytes.NewReader(body))
	decoder.DisallowUnknownFields()
	decoder.UseNumber()
	if err := decoder.Decode(target); err != nil {
		return ErrInvalid
	}
	return nil
}

func Encode(value any, maximum int) ([]byte, error) {
	body, err := json.Marshal(value)
	if err != nil || len(body) > maximum {
		return nil, ErrInvalid
	}
	return body, nil
}
