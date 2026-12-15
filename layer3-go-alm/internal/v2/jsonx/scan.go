package jsonx

import "encoding/json"

type scanner struct{ nodes int }

func (s *scanner) value(d *json.Decoder, depth int) error {
	s.nodes++
	if depth > 32 || s.nodes > 65536 {
		return ErrInvalid
	}
	token, err := d.Token()
	if err != nil {
		return err
	}
	delimiter, container := token.(json.Delim)
	if !container {
		return nil
	}
	if delimiter != '{' && delimiter != '[' {
		return ErrInvalid
	}
	return s.collection(d, delimiter, depth)
}

func (s *scanner) collection(d *json.Decoder, delimiter json.Delim, depth int) error {
	keys := map[string]bool{}
	count := 0
	for d.More() {
		count++
		if count > 8192 || delimiter == '{' && count > 128 {
			return ErrInvalid
		}
		if delimiter == '{' {
			if err := s.key(d, keys); err != nil {
				return err
			}
		}
		if err := s.value(d, depth+1); err != nil {
			return err
		}
	}
	_, err := d.Token()
	return err
}

func (s *scanner) key(d *json.Decoder, keys map[string]bool) error {
	token, err := d.Token()
	text, ok := token.(string)
	if err != nil || !ok || keys[text] {
		return ErrInvalid
	}
	keys[text] = true
	return nil
}
