package runtime

import (
	"encoding/binary"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

type decoder struct {
	header [4]byte
	prefix int
	body   []byte
	count  int
	first  time.Time
}

func (d *decoder) push(chunk []byte, received, now time.Time) ([]byte, time.Time, int, error) {
	if d.first.IsZero() {
		d.first = received
	}
	if !now.Before(d.first.Add(5 * time.Second)) {
		return nil, d.first, 0, fault.Deadline
	}
	consumed := 0
	if d.prefix < 4 {
		n := copy(d.header[d.prefix:], chunk)
		d.prefix += n
		consumed += n
		chunk = chunk[n:]
		if d.prefix != 4 {
			return nil, d.first, consumed, nil
		}
		size := binary.LittleEndian.Uint32(d.header[:])
		if size == 0 || size > jsonx.MaxBytes {
			return nil, d.first, consumed, fault.Capacity
		}
		d.body = make([]byte, int(size))
	}
	n := copy(d.body[d.count:], chunk)
	d.count += n
	consumed += n
	if d.count != len(d.body) {
		return nil, d.first, consumed, nil
	}
	body, first := d.body, d.first
	*d = decoder{}
	return body, first, consumed, nil
}
