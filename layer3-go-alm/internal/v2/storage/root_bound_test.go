package storage

import (
	"testing"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// digest is a typical SHA-256: 32 three-digit numbers in JSON.
func digest(seed int) [32]byte {
	var sum [32]byte
	for index := range sum {
		sum[index] = byte(200 + (seed+index)%50)
	}
	return sum
}

// rootWith is the manifest body of a store holding sealed segments and retired files.
func rootWith(sealed, retired int) ManifestBody {
	id := uuid.NewString()
	body := ManifestBody{Version: 2, IntentEncoding: "MFN-CI2", Owner: "layer3", StoreGeneration: uuid.NewString(),
		Snapshot:       &Snapshot{CheckpointID: id, CreatedAtUS: 2, CoveredSequence: 10, ReceiptCutoffUS: 1, File: File{Path: "checkpoint-" + id + ".mdb", Bytes: 4096}},
		SealedSegments: []Segment{}, ActivePath: "wal-" + uuid.NewString() + ".v2", RetiredFiles: []File{}}
	next := uint64(11)
	for index := 0; index < sealed; index++ {
		file := File{Path: "wal-" + uuid.NewString() + ".v2", Bytes: 4096, SHA256: digest(index)}
		body.SealedSegments = append(body.SealedSegments, Segment{File: file, StartingSequence: next, EndingSequence: next + 1})
		next += 2
	}
	for index := 0; index < retired; index++ {
		body.RetiredFiles = append(body.RetiredFiles, File{Path: "wal-" + uuid.NewString() + ".v2", Bytes: 4096, SHA256: digest(index)})
	}
	body.ActiveStartingSequence = next
	return body
}

// The writer publishes only what its own reader reads back: for every count of sealed and
// retired files, the manifest writer either refuses before writing or produces bytes the
// manifest reader accepts. (At 5938103..8541cc2 the writer accepted 1,680 sealed segments,
// 443,108 bytes, and the reader refused them: 65,536 JSON nodes.)
func TestTheWriterNeverPublishesAManifestTheReaderRefuses(t *testing.T) {
	for sealed := 0; sealed <= 4000; sealed += 40 {
		for _, retired := range []int{0, 300, 1200} {
			_, data, err := encodeManifest(rootWith(sealed, retired))
			if err != nil {
				continue
			}
			var back Manifest
			if err := decodeRoot(data, &back); err != nil {
				t.Fatalf("%d sealed and %d retired: the writer accepts %d bytes, the reader answers %v", sealed, retired, len(data), err)
			}
			if err := back.validate(); err != nil {
				t.Fatalf("%d sealed and %d retired: the reader decodes it and then refuses it: %v", sealed, retired, err)
			}
		}
	}
}

// A lease carries its manifest's sealed segments plus its own fields: the same rule holds.
func TestTheWriterNeverPublishesALeaseTheReaderRefuses(t *testing.T) {
	for sealed := 0; sealed <= 4000; sealed += 40 {
		body := rootWith(sealed, 0)
		manifest, _, err := encodeManifest(body)
		if err != nil {
			continue
		}
		active := File{Path: "pin-wal-" + uuid.NewString() + ".v2", Bytes: 24, SHA256: digest(1)}
		body.ActivePath = active.Path
		if manifest, _, err = encodeManifest(body); err != nil {
			continue
		}
		lease := Lease{uuid.NewString(), Boundary{body.StoreGeneration, body.ActiveStartingSequence - 1}, manifest, active, [32]byte{}}
		_, data, err := encodeLease(lease)
		if err != nil {
			continue
		}
		var back Lease
		if err := decodeRoot(data, &back); err != nil || back.validate() != nil {
			t.Fatalf("%d sealed: the writer accepts a %d byte lease the reader refuses: %v", sealed, len(data), err)
		}
	}
}

// The writer's own bound on sealed segments is far inside what the reader reads.
func TestTheSealedBoundIsInsideTheReadersBound(t *testing.T) {
	_, data, err := encodeManifest(rootWith(MaxSealedSegments, MaxRetiredFiles))
	if err != nil {
		t.Fatalf("a manifest at the writer's own bounds is refused: %v", err)
	}
	var back Manifest
	if err := jsonx.Decode(data, &back, true); err != nil {
		t.Fatalf("a manifest at the writer's own bounds is unreadable: %v", err)
	}
}
