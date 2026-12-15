package jsonx

import (
	"bytes"
	"encoding/json"
	"reflect"
	"strings"
)

func fields(body []byte, target reflect.Type, complete bool) error {
	if target == reflect.TypeOf(json.RawMessage{}) || target.Kind() == reflect.Interface {
		return nil
	}
	if target.Kind() == reflect.Ptr {
		if bytes.Equal(body, []byte("null")) {
			return nil
		}
		return fields(body, target.Elem(), complete)
	}
	if bytes.Equal(body, []byte("null")) {
		return ErrInvalid
	}
	switch target.Kind() {
	case reflect.Struct:
		return objectFields(body, target, complete)
	case reflect.Slice, reflect.Array:
		if target.Kind() == reflect.Array {
			var items []json.RawMessage
			if json.Unmarshal(body, &items) != nil || len(items) != target.Len() {
				return ErrInvalid
			}
		}
		return arrayFields(body, target.Elem(), complete)
	case reflect.Map:
		return mapFields(body, target.Elem(), complete)
	}
	return nil
}

func objectFields(body []byte, target reflect.Type, complete bool) error {
	var values map[string]json.RawMessage
	if json.Unmarshal(body, &values) != nil || values == nil {
		return ErrInvalid
	}
	for index := 0; index < target.NumField(); index++ {
		field := target.Field(index)
		name := strings.Split(field.Tag.Get("json"), ",")[0]
		value, ok := values[name]
		// Complete records require every field except those their own encoding may omit.
		if !ok && complete && !strings.Contains(field.Tag.Get("json"), ",omitempty") {
			return ErrInvalid
		}
		if ok {
			if err := fields(value, field.Type, complete); err != nil {
				return err
			}
		}
		delete(values, name)
	}
	if len(values) != 0 {
		return ErrInvalid
	}
	return nil
}

func arrayFields(body []byte, element reflect.Type, complete bool) error {
	var values []json.RawMessage
	if json.Unmarshal(body, &values) != nil {
		return ErrInvalid
	}
	for _, value := range values {
		if err := fields(value, element, complete); err != nil {
			return err
		}
	}
	return nil
}

func mapFields(body []byte, element reflect.Type, complete bool) error {
	var values map[string]json.RawMessage
	if json.Unmarshal(body, &values) != nil {
		return ErrInvalid
	}
	for _, value := range values {
		if err := fields(value, element, complete); err != nil {
			return err
		}
	}
	return nil
}
