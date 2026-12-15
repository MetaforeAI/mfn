package owner

import (
	"crypto/rand"
	"encoding/binary"
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

func due() time.Time { return time.Now().Add(30 * time.Second) }

var mutations = map[string]bool{"pool.put": true, "pool.delete": true, "memory.delete": true, "internal.experience.observe": true}

func request(t *testing.T, operation, pool string, payload any) protocol.Request {
	t.Helper()
	value := map[string]any{"version": 2, "request_id": "owner-test", "operation": operation, "payload": payload}
	if pool != "" {
		value["pool_id"] = pool
	}
	if mutations[operation] {
		id, err := operationID()
		if err != nil {
			t.Fatal(err)
		}
		value["operation_id"] = id
	}
	body, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	r, _, err := protocol.Decode(body, uint64(time.Now().UnixMicro()))
	if err != nil {
		t.Fatal(err)
	}
	return r
}

// engine opens an owner whose scheduler does not run: a test drives every checkpoint.
func engine(t *testing.T, config storage.Config) *Engine {
	t.Helper()
	e, err := assemble(config, graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatal(err)
	}
	close(e.done)
	cleanup(t, e)
	return e
}

func cleanup(t *testing.T, e *Engine) {
	t.Helper()
	t.Cleanup(func() {
		failed, deadline := e.journal.HasFailed(), due()
		err := e.Close(deadline)
		if failed && err == fault.WriterFailed {
			// Close joined the writer but deliberately did not dispose of its failed journal.
			err = e.journal.DestroyFailed(deadline)
		}
		if err != nil {
			t.Errorf("owner cleanup: %v", err)
		}
	})
}

func configuration(t *testing.T) storage.Config {
	t.Helper()
	root := t.TempDir()
	os.Chmod(root, 0700)
	return storage.Defaults(filepath.Join(root, "layer3"), root)
}

func create(t *testing.T, e *Engine) {
	t.Helper()
	r := request(t, "pool.put", "a", map[string]any{"capacity": 100, "vector_space": contracts.VectorSpace{ID: "test", Dimensions: 2, Mode: "caller"}})
	if response := e.Execute(r, due()); response.Status != "committed" {
		t.Fatalf("create: %+v", response)
	}
}

// told is an observe payload now in which arrived follows previous (oldest first).
func told(arrived []string, previous ...string) contracts.Observe {
	value := experience(arrived)
	value.Previous = append([]string{}, previous...)
	return value
}

// experience is an observe payload now: arrived ids, then fired id/activation pairs (which
// layer 3 validates and does not use).
func experience(arrived []string, fired ...any) contracts.Observe {
	value := contracts.Observe{OccurredAtUS: uint64(time.Now().UnixMicro()), Session: contracts.Session{Kind: "chat", ID: "s1"},
		Arrived: arrived, Previous: []string{}, Fired: []contracts.Fired{}}
	for index := 0; index < len(fired); index += 2 {
		value.Fired = append(value.Fired, contracts.Fired{MemoryID: fired[index].(string), Activation: fired[index+1].(float64)})
	}
	return value
}

// observe sends one experience through the boundary and waits for its commit.
func observe(t *testing.T, e *Engine, value contracts.Observe) protocol.Response {
	t.Helper()
	response := e.Execute(request(t, "internal.experience.observe", "a", value), due())
	nativeCommit(t, response)
	return response
}

func nativeCommit(t *testing.T, response protocol.Response) storage.Receipt {
	t.Helper()
	rows, ok := response.Receipts.([]storage.Receipt)
	if response.Status != "committed" || !ok || len(rows) != 1 || rows[0].State != "committed" {
		t.Fatalf("missing actual committed receipt: %+v", response)
	}
	return rows[0]
}

// mapping is every seed's spread answer at now: the links and weights held around each id.
func mapping(t *testing.T, e *Engine, now uint64, ids []string) map[string]string {
	t.Helper()
	result := map[string]string{}
	for _, id := range ids {
		q := contracts.Neighborhood{Seeds: []contracts.Seed{{MemoryID: id, Cue: 1}}, MaxNodes: 256}
		body, err := e.state.Neighborhood("a", q, now, due())
		if err != nil {
			t.Fatal(err)
		}
		result[id] = string(body)
	}
	return result
}

func stats(t *testing.T, e *Engine) map[string]uint64 {
	t.Helper()
	value, err := e.state.Stats(due())
	if err != nil {
		t.Fatal(err)
	}
	return value
}

func operationID() (string, error) {
	var value uuid.UUID
	if _, err := rand.Read(value[:]); err != nil {
		return "", err
	}
	var timestamp [8]byte
	binary.BigEndian.PutUint64(timestamp[:], uint64(time.Now().UnixMilli()))
	copy(value[:6], timestamp[2:])
	value[6] = value[6]&15 | 0x70
	value[8] = value[8]&63 | 0x80
	return value.String(), nil
}

func (e *Engine) snapshotForTest(deadline time.Time) (storage.Snapshot, error) {
	return e.journal.Merge(e.state, storage.Budget{Deadline: deadline})
}
