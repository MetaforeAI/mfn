package graph

import (
	"bytes"
	"encoding/binary"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// Row keys: a pool is 0+pool; a node 1+pool+0+id; a link 2+pool+0+from+to (ids as
// big-endian u64), so a pool's rows sort pools, then nodes, then links.
func poolKey(pool string) []byte           { return append([]byte{0}, pool...) }
func prefix(kind byte, pool string) []byte { return append(append([]byte{kind}, pool...), 0) }
func nodeKey(pool, id string) []byte {
	return binary.BigEndian.AppendUint64(prefix(1, pool), numeric(id))
}

// linksFrom prefixes every link a node starts (the node is the key's lower id).
func linksFrom(pool, id string) []byte {
	return binary.BigEndian.AppendUint64(prefix(2, pool), numeric(id))
}

func linkRowKey(pool string, l Link) []byte {
	return binary.BigEndian.AppendUint64(binary.BigEndian.AppendUint64(prefix(2, pool), numeric(l.From)), numeric(l.To))
}

func rowKey(value any) ([]byte, error) {
	switch v := value.(type) {
	case PoolPut:
		return poolKey(v.PoolID), nil
	case NodeRow:
		return nodeKey(v.PoolID, v.MemoryID), nil
	case LinkRow:
		return linkRowKey(v.PoolID, v.Link), nil
	}
	return nil, fault.Corrupt
}

// validRow checks one checkpoint row: its effect is authentic at the boundary and stored at
// its own key.
func validRow(key, value []byte, boundary storage.Boundary) (any, error) {
	effect, err := decode(value)
	if err != nil {
		return nil, err
	}
	if err := authentic(effect, boundary, nil); err != nil {
		return nil, err
	}
	expected, err := rowKey(effect)
	if err != nil || !bytes.Equal(expected, key) {
		return nil, fault.Corrupt
	}
	return effect, nil
}

func (s *State) Restore(key, value []byte, boundary storage.Boundary) error {
	effect, err := validRow(key, value, boundary)
	if err != nil {
		return err
	}
	return s.recoverEffect(effect)
}

func (s *State) Replay(event storage.Event) error {
	effect, err := decode(event.Payload)
	if err != nil {
		return err
	}
	id := event.Receipt.Identity()
	if err := authentic(effect, storage.Boundary{StoreGeneration: id.StoreGeneration, Sequence: id.Sequence}, &id); err != nil {
		return err
	}
	return s.recoverEffect(effect)
}

func (s *State) recoverEffect(effect any) error {
	tx, err := s.Begin(time.Now().Add(30 * time.Second))
	if err != nil {
		return err
	}
	defer tx.Close()
	apply, err := tx.change(effect)
	if err != nil {
		return err
	}
	apply()
	return nil
}
