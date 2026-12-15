package graph

import (
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// Reduce folds one committed event into checkpoint rows.
func (s *State) Reduce(rows *storage.Rows, event storage.Event) error {
	effect, err := decode(event.Payload)
	if err != nil {
		return err
	}
	id := event.Receipt.Identity()
	if err := authentic(effect, storage.Boundary{StoreGeneration: id.StoreGeneration, Sequence: id.Sequence}, &id); err != nil {
		return err
	}
	return reduce(rows, effect, id.Sequence)
}

func putRow(rows *storage.Rows, row any) error {
	key, err := rowKey(row)
	if err != nil {
		return err
	}
	body, err := jsonx.Encode(row, jsonx.MaxBytes)
	if err != nil {
		return err
	}
	return rows.Put(key, body)
}

func reduce(rows *storage.Rows, value any, sequence uint64) error {
	switch v := value.(type) {
	case PoolPut:
		return putRow(rows, v)
	case PoolDelete:
		return deletePoolRows(rows, v.PoolID)
	case NodeDelete:
		return deleteNodeRows(rows, v.PoolID, v.MemoryID, sequence)
	case Observed:
		for _, id := range v.Nodes {
			if err := putRow(rows, nodeRow(v.PoolID, id)); err != nil {
				return err
			}
		}
		for _, l := range v.Links {
			if err := putRow(rows, linkRow(v.PoolID, l)); err != nil {
				return err
			}
		}
		return nil
	}
	return fault.Unsupported
}

func deletePoolRows(rows *storage.Rows, name string) error {
	if err := rows.Delete(poolKey(name)); err != nil {
		return err
	}
	for kind := byte(1); kind <= 2; kind++ {
		if err := rows.DeletePrefix(prefix(kind, name)); err != nil {
			return err
		}
	}
	return nil
}

// deleteNodeRows removes the node row and the links it starts (keyed from it: one prefix),
// and marks the node cleared at this event. The links that end at it are keyed from the other
// node; VerifyRows removes each one written before the mark, so a delete reads the node's own
// links, never every link of its pool.
func deleteNodeRows(rows *storage.Rows, name, id string, sequence uint64) error {
	if err := rows.Delete(nodeKey(name, id)); err != nil {
		return err
	}
	if err := rows.DeletePrefix(linksFrom(name, id)); err != nil {
		return err
	}
	return rows.Mark(nodeKey(name, id), sequence)
}
