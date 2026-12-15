package runtime

import (
	"encoding/binary"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
	"testing"
	"time"
)

func frame(body string) []byte {
	return append(binary.LittleEndian.AppendUint32(nil, uint32(len(body))), body...)
}
func TestFragmentationPreservesFirstByteAndRejectsOversizeBeforeBodyAllocation(t *testing.T) {
	var fragments decoder
	start := time.Now()
	data := frame(`{"version":2}`)
	for i := range data {
		body, first, used, err := fragments.push(data[i:i+1], start.Add(time.Duration(i)*time.Millisecond), start.Add(time.Second))
		if err != nil || used != 1 || !first.Equal(start) {
			t.Fatal("fragment clock")
		}
		if i == len(data)-1 && string(body) != `{"version":2}` {
			t.Fatal("fragment body")
		}
	}
	for _, size := range []uint32{0, jsonx.MaxBytes + 1} {
		var oversized decoder
		_, _, _, err := oversized.push(binary.LittleEndian.AppendUint32(nil, size), start, start)
		if err == nil || oversized.body != nil {
			t.Fatal("oversize allocated body")
		}
	}
}
func TestQueuedRemainderKeepsOriginalReceiveTime(t *testing.T) {
	var queued decoder
	first := time.Now()
	a, b := frame(`{"a":1}`), frame(`{"b":2}`)
	chunk := append(a, b...)
	body, _, used, err := queued.push(chunk, first, first)
	if err != nil || string(body) != `{"a":1}` || used != len(a) {
		t.Fatal("coalesced first frame")
	}
	_, _, _, err = queued.push(chunk[used:], first, first.Add(6*time.Second))
	if err != fault.Deadline {
		t.Fatal("queued bytes received a fresh clock")
	}
}
