package storage

import (
	"container/heap"
	"encoding/binary"

	"github.com/google/uuid"
)

type expiration struct {
	at uint64
	id string
}
type expiryHeap []expiration

func (h expiryHeap) Len() int           { return len(h) }
func (h expiryHeap) Less(i, j int) bool { return h[i].at < h[j].at }
func (h expiryHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *expiryHeap) Push(value any)    { *h = append(*h, value.(expiration)) }
func (h *expiryHeap) Pop() any {
	old := *h
	value := old[len(old)-1]
	*h = old[:len(old)-1]
	return value
}

func issuedUS(text string) uint64 {
	id, err := uuid.Parse(text)
	if err != nil {
		return 0
	}
	var bytes [8]byte
	copy(bytes[2:], id[:6])
	return binary.BigEndian.Uint64(bytes[:]) * 1000
}

func (j *Journal) expire(now uint64) {
	for len(j.expirations) != 0 && j.expirations[0].at < now {
		value := heap.Pop(&j.expirations).(expiration)
		delete(j.ledger, value.id)
	}
}

func (j *Journal) insert(entry Entry) {
	j.ledger[entry.Receipt.OperationID] = entry
	heap.Push(&j.expirations, expiration{issuedUS(entry.Receipt.OperationID) + 604800000000, entry.Receipt.OperationID})
}
