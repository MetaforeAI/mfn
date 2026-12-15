package owner

import (
	"encoding/json"
	"reflect"
	"testing"
	"time"
)

func TestLinksReadAnswersThroughTheBoundaryAndJournalsNothing(t *testing.T) {
	e := engine(t, configuration(t))
	create(t, e)
	observe(t, e, told([]string{"3"}))
	observe(t, e, told([]string{"1", "2"}, "3"))
	observe(t, e, told([]string{"4"}))
	now := uint64(time.Now().UnixMicro())
	held, counts := mapping(t, e, now, []string{"1", "2", "3", "4"}), stats(t, e)
	before, err := e.journal.Stats(due())
	if err != nil {
		t.Fatal(err)
	}
	response := e.Execute(request(t, "internal.graph.links", "a", map[string]any{"memory_ids": []string{"4", "3", "2", "1", "99"}}), due())
	var answer struct {
		Links []struct {
			From   string  `json:"from"`
			To     string  `json:"to"`
			Weight float64 `json:"weight"`
		} `json:"links"`
	}
	if response.Status != "ok" || response.Receipts != nil || json.Unmarshal(response.Result, &answer) != nil {
		t.Fatalf("links: %+v", response)
	}
	pairs := []string{}
	for _, link := range answer.Links {
		if link.Weight <= 0 || link.Weight > 1 {
			t.Fatalf("weight %+v", link)
		}
		pairs = append(pairs, link.From+":"+link.To)
	}
	if !reflect.DeepEqual(pairs, []string{"1:2", "1:3", "2:3"}) {
		t.Fatalf("pairs %v", pairs)
	}
	after, err := e.journal.Stats(due())
	if err != nil {
		t.Fatal(err)
	}
	if after.CommittedSequence != before.CommittedSequence || after.NextSequence != before.NextSequence || after.LedgerEntries != before.LedgerEntries {
		t.Fatalf("the read journalled: %+v then %+v", before, after)
	}
	if !reflect.DeepEqual(held, mapping(t, e, now, []string{"1", "2", "3", "4"})) || !reflect.DeepEqual(counts, stats(t, e)) {
		t.Fatal("the read changed the mapping")
	}
}
