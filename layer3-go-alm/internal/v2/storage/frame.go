package storage

import (
	"encoding/binary"
	"encoding/json"
	"hash/crc32"
	"io"
	"os"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

var magic = []byte("MFNWAL2\n")

type walRecord struct {
	Kind       string          `json:"kind"`
	Receipt    *Receipt        `json:"receipt,omitempty"`
	IntentHash *[32]byte       `json:"intent_hash,omitempty"`
	Payload    json.RawMessage `json:"payload,omitempty"`
	Sequence   *uint64         `json:"sequence,omitempty"`
	Count      *uint64         `json:"count,omitempty"`
}

func encodeFrame(value any) ([]byte, error) {
	body, err := jsonx.Encode(value, jsonx.MaxBytes)
	if err != nil || len(body) == 0 {
		return nil, fault.Capacity
	}
	frame := make([]byte, 12+len(body))
	binary.LittleEndian.PutUint32(frame, uint32(len(body)))
	binary.LittleEndian.PutUint32(frame[4:], ^uint32(len(body)))
	binary.LittleEndian.PutUint32(frame[8:], crc32.ChecksumIEEE(body))
	copy(frame[12:], body)
	return frame, nil
}

func eventFrame(event Event) ([]byte, error) {
	return encodeFrame(walRecord{Kind: "event", Receipt: &event.Receipt, IntentHash: &event.IntentHash, Payload: event.Payload})
}

func readRecord(file *os.File, offset int64) (walRecord, int64, error) {
	var header [12]byte
	_, err := file.ReadAt(header[:], offset)
	if err == io.EOF {
		return walRecord{}, offset, io.EOF
	}
	if err != nil {
		return walRecord{}, offset, err
	}
	size := binary.LittleEndian.Uint32(header[:4])
	if size == 0 || size > jsonx.MaxBytes || binary.LittleEndian.Uint32(header[4:8]) != ^size {
		return walRecord{}, offset, fault.Corrupt
	}
	body := make([]byte, size)
	if _, err := file.ReadAt(body, offset+12); err != nil {
		return walRecord{}, offset, err
	}
	if crc32.ChecksumIEEE(body) != binary.LittleEndian.Uint32(header[8:]) {
		return walRecord{}, offset, fault.Corrupt
	}
	var record walRecord
	if jsonx.Decode(body, &record, false) != nil || !record.valid() || !exactRecord(body, record.Kind) {
		return record, offset, fault.Corrupt
	}
	return record, offset + 12 + int64(size), nil
}

func exactRecord(body []byte, kind string) bool {
	if kind == "event" {
		var event struct {
			Kind       string          `json:"kind"`
			Receipt    Receipt         `json:"receipt"`
			IntentHash [32]byte        `json:"intent_hash"`
			Payload    json.RawMessage `json:"payload"`
		}
		return jsonx.Decode(body, &event, true) == nil
	}
	var commit struct {
		Kind     string `json:"kind"`
		Sequence uint64 `json:"sequence"`
		Count    uint64 `json:"count"`
	}
	return jsonx.Decode(body, &commit, true) == nil
}

func (r walRecord) valid() bool {
	if r.Kind == "event" {
		return r.Receipt != nil && r.IntentHash != nil && len(r.Payload) != 0 && r.Sequence == nil && r.Count == nil && r.Receipt.State == "accepted" && r.Receipt.Identity().Validate() == nil
	}
	return r.Kind == "commit" && r.Sequence != nil && r.Count != nil && *r.Count > 0 && *r.Count <= 128 && r.Receipt == nil && r.IntentHash == nil && len(r.Payload) == 0
}

func header(file *os.File, generation string, write bool) error {
	id, err := uuid.Parse(generation)
	if err != nil {
		return fault.Corrupt
	}
	value := append(append([]byte{}, magic...), id[:]...)
	if write {
		if _, err := file.Write(value); err != nil {
			return err
		}
		return file.Sync()
	}
	actual := make([]byte, 24)
	if _, err := file.ReadAt(actual, 0); err != nil {
		return fault.Corrupt
	}
	if string(actual) != string(value) {
		return fault.Corrupt
	}
	return nil
}
