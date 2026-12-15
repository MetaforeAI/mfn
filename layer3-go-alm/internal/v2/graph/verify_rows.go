package graph

import (
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// VerifyRows checks a built checkpoint: every row is valid at its key, a node has its pool
// and its trace, and a link joins two kept nodes of its pool. It first applies the deletes'
// marks: a link written before a mark on either end is removed.
func (s *State) VerifyRows(rows *storage.Rows, boundary storage.Boundary) error {
	marked, err := rows.Marked()
	if err != nil {
		return err
	}
	var after []byte
	for {
		key, value, err := rows.Next([]byte{}, after)
		if err != nil || key == nil {
			return err
		}
		after = key
		if err := verifyRow(rows, key, value, boundary, marked); err != nil {
			return err
		}
	}
}

func verifyRow(rows *storage.Rows, key, value []byte, boundary storage.Boundary, marked bool) error {
	effect, err := validRow(key, value, boundary)
	if err != nil {
		return err
	}
	if link, ok := effect.(LinkRow); ok && marked {
		cleared, err := clearedLink(rows, link)
		if err != nil {
			return err
		}
		if cleared {
			return rows.Delete(key)
		}
	}
	return referencedRows(rows, effect)
}

// clearedLink: either end was deleted by an event after the one that last wrote the link.
func clearedLink(rows *storage.Rows, row LinkRow) (bool, error) {
	for _, id := range []string{row.Link.From, row.Link.To} {
		sequence, ok, err := rows.Cleared(nodeKey(row.PoolID, id))
		if err != nil {
			return false, err
		}
		if ok && sequence > row.Link.Sequence {
			return true, nil
		}
	}
	return false, nil
}

func referencedRows(rows *storage.Rows, effect any) error {
	var required [][]byte
	switch v := effect.(type) {
	case PoolPut:
		return nil
	case NodeRow:
		required = [][]byte{poolKey(v.PoolID), linkRowKey(v.PoolID, Link{From: v.MemoryID, To: v.MemoryID})}
	case LinkRow:
		required = [][]byte{poolKey(v.PoolID), nodeKey(v.PoolID, v.Link.From), nodeKey(v.PoolID, v.Link.To)}
	default:
		return fault.Corrupt
	}
	for _, key := range required {
		body, err := rows.Get(key)
		if err != nil {
			return err
		}
		if body == nil {
			return fault.Corrupt
		}
	}
	return nil
}
