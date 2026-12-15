package protocol

import (
	"reflect"
	"slices"
	"strconv"
	"strings"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
)

func idListPayload(count int) string {
	ids := make([]string, 0, count)
	for index := 1; index <= count; index++ {
		ids = append(ids, `"`+strconv.Itoa(index)+`"`)
	}
	return `{"memory_ids":[` + strings.Join(ids, ",") + `]}`
}

func TestLinksDecodesAsAPooledInternalRead(t *testing.T) {
	request, err := graphRequest(t, "internal.graph.links", `{"memory_ids":["3","18446744073709551615"]}`)
	value, ok := request.Action.(contracts.Links)
	if err != nil || !ok || request.Mutation || !reflect.DeepEqual(value.MemoryIDs, []string{"3", "18446744073709551615"}) {
		t.Fatalf("links: %+v %v", request.Action, err)
	}
	if _, err := graphRequest(t, "internal.graph.links", idListPayload(32)); err != nil {
		t.Fatalf("thirty-two ids refused: %v", err)
	}
	if !slices.Contains(InternalCapabilities(), "internal.graph.links") || slices.Contains(Capabilities(), "internal.graph.links") {
		t.Fatalf("links must be internal only: %v %v", InternalCapabilities(), Capabilities())
	}
}

func TestLinksRefusesEveryOutOfContractPayload(t *testing.T) {
	for _, payload := range []string{`{}`, `{"memory_ids":null}`, `{"memory_ids":[]}`, `{"memory_ids":["1"]}`,
		idListPayload(33), `{"memory_ids":["1","1"]}`, `{"memory_ids":["1","2","1"]}`,
		`{"memory_ids":["0","1"]}`, `{"memory_ids":["01","1"]}`, `{"memory_ids":["18446744073709551616","1"]}`,
		`{"memory_ids":[1,2]}`, `{"memory_ids":["1",null]}`, `{"memory_ids":["1","2"],"unknown":1}`,
		`{"memory_ids":["1","2"],"kinds":[]}`, `{"seeds":[{"memory_id":"1","cue":1}]}`} {
		_, err := graphRequest(t, "internal.graph.links", payload)
		wire, ok := err.(*WireError)
		if !ok || wire.Code != "invalid_request" || wire.Retryable {
			t.Fatalf("links accepted or misreported %s: %v", payload, err)
		}
	}
}
