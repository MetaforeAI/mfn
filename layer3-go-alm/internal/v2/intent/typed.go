package intent

import (
	"reflect"
	"strings"
)

// Value promotes typed f32 directly, never via its shortest JSON literal.
func Value(value any) (any, error) { return reflectValue(reflect.ValueOf(value)) }

func reflectValue(v reflect.Value) (any, error) {
	if !v.IsValid() || v.Kind() == reflect.Ptr && v.IsNil() {
		return nil, nil
	}
	switch v.Kind() {
	case reflect.Ptr, reflect.Interface:
		return reflectValue(v.Elem())
	case reflect.String:
		return v.String(), nil
	case reflect.Bool:
		return v.Bool(), nil
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		return v.Uint(), nil
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		return v.Int(), nil
	case reflect.Float32, reflect.Float64:
		return v.Float(), nil
	case reflect.Struct:
		return structValue(v)
	case reflect.Map:
		return mapValue(v)
	case reflect.Slice, reflect.Array:
		return sliceValue(v)
	}
	return nil, ErrInvalid
}

func structValue(v reflect.Value) (any, error) {
	result := map[string]any{}
	for index := 0; index < v.NumField(); index++ {
		name := strings.Split(v.Type().Field(index).Tag.Get("json"), ",")[0]
		if name == "" || name == "-" {
			return nil, ErrInvalid
		}
		value, err := reflectValue(v.Field(index))
		if err != nil {
			return nil, err
		}
		result[name] = value
	}
	return result, nil
}

func mapValue(v reflect.Value) (any, error) {
	if v.Type().Key().Kind() != reflect.String {
		return nil, ErrInvalid
	}
	result := map[string]any{}
	for _, key := range v.MapKeys() {
		value, err := reflectValue(v.MapIndex(key))
		if err != nil {
			return nil, err
		}
		result[key.String()] = value
	}
	return result, nil
}

func sliceValue(v reflect.Value) (any, error) {
	result := make([]any, v.Len())
	for index := range result {
		value, err := reflectValue(v.Index(index))
		if err != nil {
			return nil, err
		}
		result[index] = value
	}
	return result, nil
}

func TypedHash(value any) ([32]byte, error) {
	normalized, err := Value(value)
	if err != nil {
		return [32]byte{}, err
	}
	return Hash(normalized)
}
