package owner

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"io/fs"
	"math"
	"os"
	"path/filepath"
	"reflect"
	"strconv"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
)

// A memory's content and a known embedding that a caller might try to hand layer 3.
const contentMarker = "layer3-content-marker-7f3a9c"
const sessionMarker = "layer3-session-marker-41be07"

var knownVector = []float32{0.123456789, -0.987654321, 0.5550555, 0.3141592}

// The observe payload has no field that could carry a memory: only ids and bindings.
func TestObservePayloadTypeHasNoMemoryField(t *testing.T) {
	fields := []string{}
	kind := reflect.TypeOf(contracts.Observe{})
	for index := 0; index < kind.NumField(); index++ {
		fields = append(fields, kind.Field(index).Tag.Get("json"))
	}
	if !reflect.DeepEqual(fields, []string{"occurred_at_us", "session", "arrived", "previous", "fired", "subjects,omitempty"}) {
		t.Fatalf("observe fields: %v", fields)
	}
	fired := reflect.TypeOf(contracts.Fired{})
	if fired.NumField() != 2 || fired.Field(0).Tag.Get("json") != "memory_id" || fired.Field(1).Tag.Get("json") != "activation" {
		t.Fatal("fired carries more than an id and an activation")
	}
	binding := reflect.TypeOf(contracts.SubjectBinding{})
	if binding.NumField() != 2 || binding.Field(0).Tag.Get("json") != "memory_id" || binding.Field(1).Tag.Get("json") != "subject_ids" {
		t.Fatal("subject binding carries more than memory_id and subject_ids")
	}
}

// refused sends an observe that smuggles a memory in an extra field: it must be refused.
func refused(t *testing.T, e *Engine, field string, value any) {
	t.Helper()
	payload := map[string]any{"occurred_at_us": time.Now().UnixMicro(), "session": map[string]string{"kind": "chat", "id": "s1"},
		"arrived": []string{"900"}, "previous": []string{}, "fired": []any{}, field: value}
	operation, err := operationID()
	if err != nil {
		t.Fatal(err)
	}
	body, err := json.Marshal(map[string]any{"version": 2, "request_id": "smuggle", "operation": "internal.experience.observe",
		"pool_id": "a", "operation_id": operation, "payload": payload})
	if err != nil {
		t.Fatal(err)
	}
	answer, _, err := e.Exchange(body, time.Now())
	var response protocol.Response
	if err != nil || json.Unmarshal(answer, &response) != nil || response.Error == nil || response.Error.Code != "invalid_request" {
		t.Fatalf("observe with %s was not refused: %s %v", field, answer, err)
	}
}

func TestStoreFilesHoldNoContentNoEmbeddingAndNoSession(t *testing.T) {
	config := configuration(t)
	e := engine(t, config)
	create(t, e)
	refused(t, e, "content", contentMarker)
	refused(t, e, "embedding", map[string]any{"space_id": "test", "values": knownVector})
	refused(t, e, "memory", map[string]any{"memory_id": "900", "content": contentMarker})
	observe(t, e, told([]string{"3"}))
	first := told([]string{"1", "2"}, "3")
	first.Session.ID = sessionMarker
	observe(t, e, first)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	second := experience([]string{"2", "4"})
	second.Session.ID = sessionMarker
	observe(t, e, second)
	nativeCommit(t, e.Execute(request(t, "memory.delete", "a", contracts.MemoryRef{MemoryID: "4"}), due()))
	if err := e.Close(due()); err != nil {
		t.Fatal(err)
	}
	files := storeFiles(t, filepath.Dir(config.Directory))
	if len(files) < 3 {
		t.Fatalf("expected journal, manifest and checkpoint files, found %d", len(files))
	}
	for path, body := range files {
		for _, needle := range forbidden() {
			if bytes.Contains(body, needle) {
				t.Fatalf("%s holds %q", path, needle)
			}
		}
	}
	reopened := engine(t, config)
	if counts := stats(t, reopened); counts["nodes"] != 3 || counts["associations"] != 3+3 {
		t.Fatalf("mapping after reopen: %v", counts)
	}
}

// forbidden are the markers and the vector as f32 bytes (both orders) and as decimal text.
func forbidden() [][]byte {
	result := [][]byte{[]byte(contentMarker), []byte(sessionMarker)}
	little, big := []byte{}, []byte{}
	for _, value := range knownVector {
		little = binary.LittleEndian.AppendUint32(little, math.Float32bits(value))
		big = binary.BigEndian.AppendUint32(big, math.Float32bits(value))
		result = append(result, []byte(strconv.FormatFloat(float64(value), 'g', -1, 32)))
	}
	return append(result, little, big)
}

// storeFiles reads every regular file the owner wrote: journal, manifest, checkpoint, locks.
func storeFiles(t *testing.T, root string) map[string][]byte {
	t.Helper()
	files := map[string][]byte{}
	err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		body, err := os.ReadFile(path)
		files[path] = body
		return err
	})
	if err != nil {
		t.Fatal(err)
	}
	return files
}
