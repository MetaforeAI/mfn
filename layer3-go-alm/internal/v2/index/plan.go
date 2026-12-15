package index

import (
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"time"
)

type Plan[V any] struct {
	next    *Table[V]
	writes  []Pair[V]
	removes []string
	rebuilt bool
}

func (p Plan[V]) Target() *Table[V] { return p.next }
func (p Plan[V]) Bytes() uint64     { return p.next.Bytes() }

func Prepare[V any](table *Table[V], writes []Pair[V], removes []string, deadline time.Time) (Plan[V], error) {
	if !time.Now().Before(deadline) {
		return Plan[V]{}, fault.Deadline
	}
	if table == nil {
		table = New[V]()
	}
	deleted, count := resultingCount(table, writes, removes)
	needed := 0
	if count > 0 {
		needed = 8
		for needed < count*2 {
			needed *= 2
		}
	}
	result := Plan[V]{table, writes, removes, false}
	occupied := table.count + table.tombstones + len(writes)
	if needed <= len(table.slots) && needed >= len(table.slots)/4 && 4*occupied <= 3*len(table.slots) {
		return result, nil
	}
	if !time.Now().Before(deadline) {
		return result, fault.Deadline
	}
	result.next = &Table[V]{slots: make([]slot[V], needed)}
	result.rebuilt = true
	for key, value := range table.All() {
		if !time.Now().Before(deadline) {
			return result, fault.Deadline
		}
		if !deleted[key] {
			result.next.put(key, value)
		}
	}
	for _, entry := range writes {
		result.next.put(entry.Key, entry.Value)
	}
	return result, nil
}

func (p Plan[V]) Apply() *Table[V] {
	if p.rebuilt {
		return p.next
	}
	for _, key := range p.removes {
		p.next.remove(key)
	}
	for _, entry := range p.writes {
		p.next.put(entry.Key, entry.Value)
	}
	return p.next
}

func resultingCount[V any](table *Table[V], writes []Pair[V], removes []string) (map[string]bool, int) {
	deleted := map[string]bool{}
	for _, key := range removes {
		deleted[key] = true
	}
	added := map[string]bool{}
	for _, entry := range writes {
		added[entry.Key] = true
	}
	count := table.Len()
	for key := range deleted {
		if _, ok := table.Get(key); ok {
			count--
		}
	}
	for key := range added {
		if _, ok := table.Get(key); !ok || deleted[key] {
			count++
		}
	}
	return deleted, count
}
