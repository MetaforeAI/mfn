package owner

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/intent"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// corruptEffect is an observe effect for the event at sequence, broken as kind says.
func corruptEffect(kind string, sequence uint64) map[string]any {
	written := func(from, to string, weight float64) map[string]any {
		return map[string]any{"from": from, "to": to, "weight": weight, "potentiations": 1, "last_potentiated_at_us": 1, "sequence": sequence}
	}
	link := written("1", "2", .28)
	links := []any{written("1", "1", 1), written("2", "2", 1), link}
	effect := map[string]any{"format_version": graph.FormatVersion, "kind": "experience_observe", "pool_id": "a", "nodes": []string{"1", "2"}, "links": links}
	switch kind {
	case "sequence":
		link["sequence"] = sequence + 1
	case "version":
		delete(effect, "format_version")
	case "weight":
		link["weight"] = 0
	case "order":
		link["from"], link["to"] = "2", "1"
	case "endpoint":
		effect["nodes"], effect["links"] = []string{"1"}, []any{links[0], link}
	case "content":
		effect["content"] = "a memory"
	}
	return effect
}

// commitRaw journals body as a committed event, bypassing preparation.
func commitRaw(t *testing.T, e *Engine, body func(sequence uint64) []byte) {
	t.Helper()
	id, _ := operationID()
	hash, _ := intent.TypedHash(map[string]string{"raw": id})
	receipt, duplicate, err := e.journal.Probe(id, hash, due())
	if err != nil || duplicate {
		t.Fatal(err)
	}
	if err := e.journal.Admit(receipt, hash, body(receipt.Sequence), func() {}, due()); err != nil {
		t.Fatal(err)
	}
	if result := e.journal.Wait(receipt, due()); result.State != "committed" {
		t.Fatalf("not committed: %+v", result)
	}
}

// reopenFails closes e, appends a torn tail and proves the store refuses to open unchanged.
func reopenFails(t *testing.T, e *Engine, config storage.Config) error {
	t.Helper()
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	path := config.Directory + "/journal.v2"
	file, err := os.OpenFile(path, os.O_APPEND|os.O_WRONLY, 0)
	if err != nil {
		t.Fatal(err)
	}
	file.Write([]byte{1, 2, 3})
	file.Close()
	before, _ := os.ReadFile(path)
	next, err := open(config, 1024*1024, graph.DefaultConfig())
	if err == nil {
		next.Close(due())
		t.Fatal("corrupt store opened")
	}
	if after, _ := os.ReadFile(path); !bytes.Equal(after, before) {
		t.Fatal("corrupt committed source truncated")
	}
	return err
}

func TestCorruptCommittedEffectsArePreservedBeforeTailTrim(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	commitRaw(t, e, func(sequence uint64) []byte {
		body, _ := json.Marshal(corruptEffect("none", sequence))
		return body
	})
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	if e = engine(t, config); stats(t, e)["associations"] != 3 {
		t.Fatal("the uncorrupted control effect did not restore")
	}
	for _, kind := range []string{"sequence", "version", "weight", "order", "endpoint", "content"} {
		config := configuration(t)
		e := engine(t, config)
		create(t, e)
		commitRaw(t, e, func(sequence uint64) []byte {
			body, _ := json.Marshal(corruptEffect(kind, sequence))
			return body
		})
		reopenFails(t, e, config)
	}
}

// A store the record-keeping layer wrote (format 1) refuses to open with the format error.
func TestStoreOfTheRecordKeepingLayerRefusesWithAClearMessage(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	commitRaw(t, e, func(uint64) []byte {
		return []byte(`{"format_version":1,"kind":"pool_put","pool_id":"a","descriptor":{"vector_space":{"id":"caller-patterns","dimensions":256,"mode":"caller"},"capacity":10}}`)
	})
	if err := reopenFails(t, e, config); !errors.Is(err, graph.ErrFormat) {
		t.Fatalf("format 1 store: %v", err)
	}
}

// A store whose links were made from what fired (format 2) refuses to open with its own error:
// read as links between turns of one session they would be misread.
func TestStoreOfLinksFromWhatFiredRefusesWithAClearMessage(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	commitRaw(t, e, func(uint64) []byte {
		return []byte(`{"format_version":2,"kind":"pool_put","pool_id":"a","descriptor":{"vector_space":{"id":"test","dimensions":2,"mode":"caller"},"capacity":10}}`)
	})
	if err := reopenFails(t, e, config); !errors.Is(err, graph.ErrFiredFormat) {
		t.Fatalf("format 2 store: %v", err)
	}
}

func TestUnsupportedLegacyStorageIsPreservedWithoutMigration(t *testing.T) {
	config := configuration(t)
	os.MkdirAll(config.Directory, 0700)
	path := config.Directory + "/prototype.aof"
	if err := os.WriteFile(path, []byte("legacy exact bytes"), 0600); err != nil {
		t.Fatal(err)
	}
	if next, err := open(config, 1024*1024, graph.DefaultConfig()); err == nil {
		next.Close(due())
		t.Fatal("legacy storage accepted")
	}
	body, err := os.ReadFile(path)
	if err != nil || string(body) != "legacy exact bytes" {
		t.Fatal("legacy source modified")
	}
}
