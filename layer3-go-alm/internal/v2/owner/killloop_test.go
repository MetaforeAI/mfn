package owner

import (
	"bufio"
	"encoding/json"
	"fmt"
	"math"
	"math/rand"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

// TestKillLoopChild is the killed process: a real owner merging constantly, a sequential
// acknowledged workload, and a concurrent loop of seals, pins and releases.
func TestKillLoopChild(t *testing.T) {
	dir := os.Getenv("QA_L13_CHILD_DIR")
	if dir == "" {
		t.Skip("child of TestAKillAtAnyMomentKeepsEveryAcknowledgedOperation")
	}
	start, _ := strconv.Atoi(os.Getenv("QA_L13_START"))
	t0, _ := strconv.ParseUint(os.Getenv("QA_L13_T0"), 10, 64)
	e, err := assemble(storage.Defaults(filepath.Join(dir, "layer3"), dir), graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		fmt.Fprintf(os.Stdout, "OPENFAIL %v\n", err)
		t.Fatal(err)
	}
	e.policy = checkpointPolicy{floor: 0, interval: 0, ratio: 1 << 20, deadline: time.Second, limit: time.Hour}
	go e.schedule()
	if start == 0 {
		r := request(t, "pool.put", "a", map[string]any{"capacity": 1 << 20, "vector_space": contracts.VectorSpace{ID: "test", Dimensions: 2, Mode: "caller"}})
		nativeCommit(t, e.Execute(r, due()))
	}
	go controlTraffic(t, e, start)
	for n := start; ; n++ {
		method, pool, payload := qaRequest(t, qaScript(n), t0)
		if response := e.Execute(request(t, method, pool, payload), due()); response.Status != "committed" {
			fmt.Fprintf(os.Stdout, "FAIL %d %s %+v\n", n, response.Status, response.Error)
			os.Exit(3)
		}
		fmt.Fprintf(os.Stdout, "ACK %d\n", n)
	}
}

// controlTraffic seals, pins and releases at random moments.
func controlTraffic(t *testing.T, e *Engine, start int) {
	rnd := rand.New(rand.NewSource(int64(start) + 1))
	for {
		time.Sleep(time.Duration(rnd.Intn(40)) * time.Millisecond)
		id := fmt.Sprintf("10000000-abcd-4000-8000-%012x", rnd.Intn(5))
		switch rnd.Intn(3) {
		case 0:
			e.Execute(request(t, "admin.snapshot", "", map[string]any{}), due())
		case 1:
			e.Execute(request(t, "admin.checkpoint.pin", "", map[string]any{"lease_id": id}), due())
		default:
			e.Execute(request(t, "admin.checkpoint.release", "", map[string]any{"lease_id": id}), due())
		}
	}
}

type qaStore struct {
	nodes     map[int]float64 // present node -> strength
	links     map[[2]int]float64
	nodeCount uint64
	linkCount uint64
}

func qaRead(t *testing.T, e *Engine, t0 uint64) *qaStore {
	t.Helper()
	s := &qaStore{nodes: map[int]float64{}, links: map[[2]int]float64{}}
	counts := stats(t, e)
	s.nodeCount, s.linkCount = counts["nodes"], counts["associations"]
	for i := 0; i < qaUniverse; i++ {
		if strength, ok := qaStrength(t, e, i, t0); ok {
			s.nodes[i] = strength
		}
	}
	for a := 0; a < qaUniverse; a++ {
		for b := a + 1; b < qaUniverse; b++ {
			if weight, ok := qaLink(t, e, a, b, t0); ok {
				s.links[[2]int{a, b}] = weight
			}
		}
	}
	return s
}

func qaStrength(t *testing.T, e *Engine, i int, t0 uint64) (float64, bool) {
	q := contracts.Neighborhood{Seeds: []contracts.Seed{{MemoryID: qaID(i), Cue: 1}}, MaxNodes: 256}
	body, err := e.state.Neighborhood("a", q, t0, due())
	if err != nil {
		t.Fatal(err)
	}
	var r struct {
		Nodes []struct {
			MemoryID string  `json:"memory_id"`
			Strength float64 `json:"strength"`
		} `json:"nodes"`
		Missing []string `json:"missing_seeds"`
	}
	if json.Unmarshal(body, &r) != nil {
		t.Fatal("neighborhood answer")
	}
	for _, n := range r.Nodes {
		if len(r.Missing) == 0 && n.MemoryID == qaID(i) {
			return n.Strength, true
		}
	}
	return 0, false
}

func qaLink(t *testing.T, e *Engine, a, b int, t0 uint64) (float64, bool) {
	body, err := e.state.Links("a", contracts.Links{MemoryIDs: []string{qaID(a), qaID(b)}}, t0, due())
	if err != nil {
		t.Fatal(err)
	}
	var r struct {
		Links []struct {
			Weight float64 `json:"weight"`
		} `json:"links"`
	}
	if json.Unmarshal(body, &r) != nil {
		t.Fatal("links answer")
	}
	if len(r.Links) == 1 {
		return r.Links[0].Weight, true
	}
	return 0, false
}

// differs describes the first way the store disagrees with the model, or "".
func (s *qaStore) differs(m *qaModel) string {
	for i := 0; i < qaUniverse; i++ {
		if _, in := s.nodes[i]; in != m.nodes[i] {
			return fmt.Sprintf("node %d: store %v model %v", i, in, m.nodes[i])
		}
	}
	for k, w := range m.links {
		got, ok := s.links[k]
		if k[0] != k[1] && (!ok || math.Abs(got-w) > 1e-9) {
			return fmt.Sprintf("link %v: store %v (present %v) model %v", k, got, ok, w)
		}
	}
	for k := range s.links {
		if _, ok := m.links[k]; !ok {
			return fmt.Sprintf("link %v exists in the store, not in the model", k)
		}
	}
	if s.nodeCount != uint64(len(m.nodes)) || s.linkCount != uint64(len(m.links)) {
		return fmt.Sprintf("counts: store nodes %d links %d, model nodes %d links %d", s.nodeCount, s.linkCount, len(m.nodes), len(m.links))
	}
	return ""
}

// runChild starts the child at operation applied, kills it after a random moment and returns
// the last operation it acknowledged.
func runChild(t *testing.T, dir string, applied int, t0 uint64, rnd *rand.Rand) int {
	t.Helper()
	cmd := exec.Command(os.Args[0], "-test.run=^TestKillLoopChild$", "-test.v", "-test.timeout=1h")
	cmd.Env = append(os.Environ(), "QA_L13_CHILD_DIR="+dir, "QA_L13_START="+strconv.Itoa(applied), "QA_L13_T0="+strconv.FormatUint(t0, 10))
	out, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	cmd.Stderr = os.Stderr
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	lines := acknowledgements(t, out)
	acked, deadline := applied-1, time.After(time.Duration(200+rnd.Intn(1800))*time.Millisecond)
	for waiting := true; waiting; {
		select {
		case n, ok := <-lines:
			acked, waiting = max(acked, n), ok
		case <-deadline:
			waiting = false
		}
	}
	cmd.Process.Kill()
	cmd.Wait()
	for n := range lines {
		acked = max(acked, n)
	}
	return acked
}

func acknowledgements(t *testing.T, out interface{ Read([]byte) (int, error) }) chan int {
	lines := make(chan int, 1<<16)
	go func() {
		defer close(lines)
		scanner := bufio.NewScanner(out)
		for scanner.Scan() {
			text := scanner.Text()
			if n, err := strconv.Atoi(strings.TrimPrefix(text, "ACK ")); strings.HasPrefix(text, "ACK ") && err == nil {
				lines <- n
			} else if strings.HasPrefix(text, "FAIL") || strings.HasPrefix(text, "OPENFAIL") {
				t.Errorf("child: %s", text)
			}
		}
	}()
	return lines
}
