package jsonx

import "strconv"

// encoding/json replaces lone UTF-16 surrogates. Canonical v2 must reject them,
// not silently change content. The normal decoder still validates JSON syntax.
func escapes(body []byte) bool {
	for index := 0; index < len(body); index++ {
		if body[index] != '\\' {
			continue
		}
		index++
		if index >= len(body) {
			return false
		}
		if body[index] != 'u' {
			continue
		}
		first, ok := escapedUnit(body, index)
		if !ok {
			return false
		}
		index += 4
		if first >= 0xdc00 && first <= 0xdfff {
			return false
		}
		if first < 0xd800 || first > 0xdbff {
			continue
		}
		if index+2 >= len(body) || body[index+1] != '\\' || body[index+2] != 'u' {
			return false
		}
		second, ok := escapedUnit(body, index+2)
		if !ok || second < 0xdc00 || second > 0xdfff {
			return false
		}
		index += 6
	}
	return true
}

func escapedUnit(body []byte, index int) (uint64, bool) {
	if index+5 > len(body) {
		return 0, false
	}
	value, err := strconv.ParseUint(string(body[index+1:index+5]), 16, 16)
	return value, err == nil
}
