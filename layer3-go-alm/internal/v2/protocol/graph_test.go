package protocol

import (
	"encoding/json"
	"reflect"
	"strconv"
	"strings"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

func graphRequest(t *testing.T, operation string, payload string) (Request, error) {
	t.Helper()
	value := map[string]any{"version": 2, "request_id": "graph-case", "operation": operation, "pool_id": "fixture", "payload": json.RawMessage(payload)}
	if operation == "internal.experience.observe" {
		value["operation_id"] = "0199dab0-0000-7000-8000-000000000001"
	}
	body, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	request, _, err := Decode(body, fixtures(t).NowUS)
	return request, err
}

const observeExample = `{"occurred_at_us":1794688704539627,"session":{"kind":"chat","id":"s1"},"arrived":["41","42"],"previous":["40"],"fired":[{"memory_id":"17","activation":0.81}]}`

func TestNeighborhoodDecodesDefaultsAndRefusesRecordFields(t *testing.T) {
	request, err := graphRequest(t, "internal.graph.neighborhood", `{"seeds":[{"memory_id":"1","cue":0.5}]}`)
	value, ok := request.Action.(contracts.Neighborhood)
	if err != nil || !ok || request.Mutation || value.Seeds[0].Cue != .5 || value.MaxNodes != 256 {
		t.Fatalf("neighborhood defaults: %+v %v", request.Action, err)
	}
	seed := `{"memory_id":"1","cue":1}`
	many := `[`
	for index := 1; index <= 65; index++ {
		many += `{"memory_id":"` + strconv.Itoa(index) + `","cue":1},`
	}
	many = strings.TrimSuffix(many, ",") + `]`
	for _, payload := range []string{`{}`, `{"seeds":[]}`, `{"seeds":` + many + `}`, `{"seeds":[{"memory_id":"0","cue":1}]}`,
		`{"seeds":["1"]}`, `{"seeds":[{"memory_id":"1","cue":0}]}`, `{"seeds":[{"memory_id":"1","cue":1.5}]}`, `{"seeds":[` + seed + `,` + seed + `]}`,
		`{"seeds":[` + seed + `],"max_depth":2}`, `{"seeds":[` + seed + `],"max_nodes":257}`, `{"seeds":[` + seed + `],"kinds":null}`,
		`{"seeds":[` + seed + `],"kinds":["together"]}`, `{"seeds":[` + seed + `],"scope_any":[]}`,
		`{"seeds":[` + seed + `],"embedding":null}`, `{"seeds":[` + seed + `],"embedding":{"space_id":"s","values":[1]}}`,
		`{"seeds":[` + seed + `],"unknown":1}`} {
		if _, err := graphRequest(t, "internal.graph.neighborhood", payload); err == nil {
			t.Fatalf("neighborhood accepted %s", payload)
		}
	}
}

func TestObserveDecodesTheContractExampleAsAMutation(t *testing.T) {
	request, err := graphRequest(t, "internal.experience.observe", observeExample)
	value, ok := request.Action.(contracts.Observe)
	expected := contracts.Observe{OccurredAtUS: 1794688704539627, Session: contracts.Session{Kind: "chat", ID: "s1"},
		Arrived: []string{"41", "42"}, Previous: []string{"40"}, Fired: []contracts.Fired{{MemoryID: "17", Activation: .81}}}
	if err != nil || !ok || !request.Mutation || !reflect.DeepEqual(value, expected) {
		t.Fatalf("observe: %+v %v", request.Action, err)
	}
	if _, err := request.IntentHash(); err != nil {
		t.Fatal(err)
	}
	empty := `{"occurred_at_us":1,"session":{"kind":"feed","id":"f"},"arrived":["1","2","3","4"],"previous":[],"fired":[]}`
	if _, err := graphRequest(t, "internal.experience.observe", empty); err != nil {
		t.Fatalf("observe with no previous or fired refused: %v", err)
	}
}

// replace swaps one field of the contract example for value ("" removes it).
func replace(t *testing.T, field, value string) string {
	t.Helper()
	var fields map[string]json.RawMessage
	if err := json.Unmarshal([]byte(observeExample), &fields); err != nil {
		t.Fatal(err)
	}
	if value == "" {
		delete(fields, field)
	} else {
		fields[field] = json.RawMessage(value)
	}
	body, err := json.Marshal(fields)
	if err != nil {
		t.Fatal(err)
	}
	return string(body)
}

func firedList(count int) string {
	items := make([]string, 0, count)
	for index := 1; index <= count; index++ {
		items = append(items, `{"memory_id":"`+strconv.Itoa(1000+index)+`","activation":0.5}`)
	}
	return `[` + strings.Join(items, ",") + `]`
}

func TestObserveRefusesEveryOutOfContractPayload(t *testing.T) {
	cases := [][2]string{
		{"occurred_at_us", ""}, {"session", ""}, {"arrived", ""}, {"previous", ""}, {"fired", ""},
		{"content", `"a memory"`}, {"embedding", `{"space_id":"s","values":[1]}`}, {"sequence", `[]`}, {"tags", `[]`},
		{"occurred_at_us", `-1`}, {"occurred_at_us", `null`}, {"session", `{"kind":"thread","id":"s1"}`},
		{"session", `{"kind":"chat","id":""}`}, {"session", `{"kind":"chat"}`}, {"session", `{"kind":"chat","id":"s","x":1}`},
		{"arrived", `[]`}, {"arrived", `["1","2","3","4","5"]`}, {"arrived", `["41","41"]`}, {"arrived", `["0"]`},
		{"arrived", `["01"]`}, {"arrived", `["18446744073709551616"]`}, {"arrived", `[41]`},
		{"previous", `["1","2","3","4"]`}, {"previous", `["41"]`}, {"previous", `["x"]`},
		{"fired", firedList(33)}, {"fired", `[{"memory_id":"41","activation":0.5}]`},
		{"fired", `[{"memory_id":"17","activation":0}]`}, {"fired", `[{"memory_id":"17","activation":1.01}]`},
		{"fired", `[{"memory_id":"17","activation":0.5},{"memory_id":"17","activation":0.4}]`},
		{"fired", `[{"memory_id":"17"}]`}, {"fired", `[{"memory_id":"17","activation":0.5,"cosine":0.5}]`},
	}
	for _, item := range cases {
		payload := replace(t, item[0], item[1])
		_, err := graphRequest(t, "internal.experience.observe", payload)
		wire, ok := err.(*WireError)
		if !ok || wire.Code != "invalid_request" || wire.Retryable {
			t.Fatalf("observe accepted or misreported %s: %v", payload, err)
		}
	}
	if _, err := graphRequest(t, "internal.experience.observe", replace(t, "fired", firedList(32))); err != nil {
		t.Fatalf("32 fired refused: %v", err)
	}
}

// The layer serves pools, deletes, links, spreading and observe; nothing that carries a memory.
func TestRecordOperationsAreUnsupported(t *testing.T) {
	for _, operation := range []string{"memory.put", "memory.get", "memory.peek", "memory.search", "association.put",
		"association.get", "association.delete", "internal.memory.inspect", "internal.memory.expire", "internal.graph.reinforce"} {
		_, err := graphRequest(t, operation, `{}`)
		wire, ok := err.(*WireError)
		if !ok || wire.Code != "unsupported_operation" {
			t.Fatalf("%s: %v", operation, err)
		}
	}
	served := append(Capabilities(), InternalCapabilities()...)
	for _, name := range served {
		if strings.HasPrefix(name, "association.") || name == "memory.put" || name == "memory.get" || name == "memory.peek" || name == "memory.search" {
			t.Fatalf("serves %s", name)
		}
	}
	if !reflect.DeepEqual(InternalCapabilities(), []string{"internal.experience.observe", "internal.graph.links", "internal.graph.neighborhood"}) {
		t.Fatalf("internal capabilities: %v", InternalCapabilities())
	}
}
