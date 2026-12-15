// Package index owns exact-size canonical index arrays. Plans allocate privately;
// Apply only swaps prepared storage or edits prepaid slots, never grows a map.
package index

import (
	"iter"
	"unsafe"
)

type slot[V any] struct {
	key   string
	value V
	state uint8
}

// Table is open addressing with linear probing. A removed item leaves a tombstone (state 2) so
// later probes continue past it; tombstones counts them, and Prepare rebuilds the table once
// live items plus tombstones could pass three quarters of the slots, so a quarter of the slots
// always stays never used and every probe ends within a bounded run.
type Table[V any] struct {
	slots      []slot[V]
	count      int
	tombstones int
}
type Pair[V any] struct {
	Key   string
	Value V
}

func New[V any]() *Table[V] { return &Table[V]{} }
func (t *Table[V]) Len() int {
	if t == nil {
		return 0
	}
	return t.count
}
func (t *Table[V]) Bytes() uint64 {
	if t == nil {
		return 0
	}
	return uint64(cap(t.slots)) * uint64(unsafe.Sizeof(slot[V]{}))
}

func hash(key string) uint64 {
	value := uint64(14695981039346656037)
	for index := range key {
		value = (value ^ uint64(key[index])) * 1099511628211
	}
	return value
}

func (t *Table[V]) locate(key string) (int, bool) {
	if t == nil || len(t.slots) == 0 {
		return -1, false
	}
	start := int(hash(key) & uint64(len(t.slots)-1))
	deleted := -1
	for offset := 0; offset < len(t.slots); offset++ {
		at := (start + offset) & (len(t.slots) - 1)
		s := &t.slots[at]
		if s.state == 0 {
			if deleted >= 0 {
				at = deleted
			}
			return at, false
		}
		if s.state == 2 {
			if deleted < 0 {
				deleted = at
			}
			continue
		}
		if s.key == key {
			return at, true
		}
	}
	return deleted, false
}

func (t *Table[V]) Get(key string) (V, bool) {
	at, ok := t.locate(key)
	if !ok {
		var zero V
		return zero, false
	}
	return t.slots[at].value, true
}
func (t *Table[V]) Value(key string) V { value, _ := t.Get(key); return value }

func (t *Table[V]) put(key string, value V) {
	at, exists := t.locate(key)
	if at < 0 {
		panic("prepared index capacity invariant")
	}
	if t.slots[at].state == 2 {
		t.tombstones--
	}
	t.slots[at] = slot[V]{key, value, 1}
	if !exists {
		t.count++
	}
}
func (t *Table[V]) remove(key string) {
	at, exists := t.locate(key)
	if !exists {
		return
	}
	var zero V
	t.slots[at] = slot[V]{value: zero, state: 2}
	t.count--
	t.tombstones++
}

func (t *Table[V]) All() iter.Seq2[string, V] {
	return func(yield func(string, V) bool) {
		if t == nil {
			return
		}
		for _, s := range t.slots {
			if s.state == 1 && !yield(s.key, s.value) {
				return
			}
		}
	}
}
