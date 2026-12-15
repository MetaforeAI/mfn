package storage

import (
	"errors"
	"strings"
	"time"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/intent"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

type Lease struct {
	LeaseID    string   `json:"lease_id"`
	Boundary   Boundary `json:"boundary"`
	Manifest   Manifest `json:"manifest"`
	ActiveFile File     `json:"active_file"`
	SHA256     [32]byte `json:"sha256"`
}

func (l Lease) validate() error {
	if _, err := contracts.NormalizeUUID(l.LeaseID, false); err != nil {
		return fault.Corrupt
	}
	if err := l.Manifest.validate(); err != nil {
		return err
	}
	b := l.Manifest.Body
	if l.Boundary.StoreGeneration != b.StoreGeneration || l.Boundary.Sequence != b.ActiveStartingSequence-1 || l.ActiveFile.Bytes != 24 || l.ActiveFile.Path != b.ActivePath {
		return fault.Corrupt
	}
	expected := l.SHA256
	l.SHA256 = [32]byte{}
	hash, err := intent.TypedHash(l)
	if err != nil || hash != expected {
		return fault.Corrupt
	}
	return nil
}

func (j *Journal) readPins() ([]Lease, error) {
	dir, err := j.dir.Child("pins")
	if err != nil {
		return nil, err
	}
	defer dir.Close()
	names, err := dir.Names()
	if err != nil {
		return nil, err
	}
	result := []Lease{}
	for _, name := range names {
		if strings.HasPrefix(name, "pending-") {
			continue
		}
		if !strings.HasSuffix(name, ".json") || len(result) >= 128 {
			return nil, fault.Corrupt
		}
		body, err := dir.Read(name, MaxRootBytes)
		if err != nil {
			return nil, err
		}
		var lease Lease
		if decodeRoot(body, &lease) != nil || lease.validate() != nil || name != lease.LeaseID+".json" || lease.Boundary.StoreGeneration != j.generation {
			return nil, fault.Corrupt
		}
		result = append(result, lease)
	}
	return result, nil
}

func (j *Journal) Pin(id string, deadline time.Time) (Lease, error) {
	canonical, err := contracts.NormalizeUUID(id, false)
	if err != nil {
		return Lease{}, err
	}
	id = canonical
	if _, err := j.Flush(deadline); err != nil {
		return Lease{}, err
	}
	if err := secure.Until(&j.disk, deadline); err != nil {
		return Lease{}, err
	}
	defer j.disk.Unlock()
	pins, err := j.readPins()
	if err != nil {
		return Lease{}, err
	}
	for _, pin := range pins {
		if pin.LeaseID == id {
			return pin, nil
		}
	}
	if len(pins) == 128 {
		return Lease{}, fault.Capacity
	}
	if err := j.seal(); errors.Is(err, fault.Capacity) {
		return Lease{}, err
	} else if err != nil {
		j.Fence(err)
		return Lease{}, err
	}
	return j.createPin(id)
}

func (j *Journal) createPin(id string) (Lease, error) {
	body := copyBody(j.root.Body)
	body.RetiredFiles = []File{}
	body.ActivePath = "pin-wal-" + uuid.NewString() + ".v2"
	file, err := j.newWAL(body.ActivePath, j.generation)
	if err != nil {
		return Lease{}, err
	}
	if err := file.Close(); err != nil {
		return Lease{}, err
	}
	active, err := descriptor(j.dir, body.ActivePath)
	if err != nil {
		return Lease{}, err
	}
	manifest, _, err := encodeManifest(body)
	if err != nil {
		return Lease{}, err
	}
	lease, data, err := encodeLease(Lease{id, Boundary{j.generation, j.sequence}, manifest, active, [32]byte{}})
	if err != nil {
		return Lease{}, err
	}
	dir, err := j.dir.Child("pins")
	if err != nil {
		return Lease{}, err
	}
	defer dir.Close()
	if err := dir.Atomic(id+".json", data); err != nil {
		return Lease{}, err
	}
	return lease, nil
}

func (j *Journal) Release(id string, deadline time.Time) error {
	canonical, err := contracts.NormalizeUUID(id, false)
	if err != nil {
		return err
	}
	if err := j.release(canonical, deadline); err != nil {
		return err
	}
	return j.collect(deadline)
}

// release retires the lease's own active header and removes the lease, under the disk gate.
func (j *Journal) release(id string, deadline time.Time) error {
	if err := secure.Until(&j.disk, deadline); err != nil {
		return err
	}
	defer j.disk.Unlock()
	pins, err := j.readPins()
	if err != nil {
		return err
	}
	for _, pin := range pins {
		if pin.LeaseID == id {
			return j.unpin(pin)
		}
	}
	return nil
}

// unpin removes the lease, then its own immutable active header, which nothing else names.
// A kill between the two leaves an unnamed pin header, which the next open reclaims.
func (j *Journal) unpin(pin Lease) error {
	dir, err := j.dir.Child("pins")
	if err != nil {
		return err
	}
	defer dir.Close()
	if err := dir.Remove(pin.LeaseID + ".json"); err != nil {
		return err
	}
	if err := dir.Sync(); err != nil {
		return err
	}
	if err := j.discard(pin.ActiveFile); err != nil {
		return err
	}
	return j.dir.Sync()
}
