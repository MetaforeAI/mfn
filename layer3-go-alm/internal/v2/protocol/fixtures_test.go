package protocol

import (
	"bytes"
	_ "embed"
	"encoding/hex"
	"encoding/json"
	"github.com/mfn/layer3_alm/internal/v2/intent"
	"testing"
)

//go:embed fixtures.json
var fixtureBody []byte

type fixtureSet struct {
	NowUS    uint64        `json:"now_us"`
	Requests []requestCase `json:"requests"`
	Invalid  []invalidCase `json:"invalid_payloads"`
}
type requestCase struct {
	Request   json.RawMessage `json:"request"`
	Supported bool            `json:"supported"`
	Intent    json.RawMessage `json:"intent"`
	SHA256    string          `json:"sha256"`
}
type invalidCase struct {
	Operation string          `json:"operation"`
	Payload   json.RawMessage `json:"payload"`
}

func fixtures(t *testing.T) fixtureSet {
	t.Helper()
	var value fixtureSet
	if err := json.Unmarshal(fixtureBody, &value); err != nil {
		t.Fatal(err)
	}
	return value
}

func TestFrozenCrossLanguageTypedOperationsDefaultsF32AndLargeIntegers(t *testing.T) {
	data := fixtures(t)
	for _, item := range data.Requests {
		request, _, err := Decode(item.Request, data.NowUS)
		if !item.Supported {
			if err == nil {
				t.Fatalf("unsupported operation admitted: %s", item.Request)
			}
			continue
		}
		if err != nil {
			t.Fatalf("request %s: %v", item.Request, err)
		}
		actual, err := request.IntentHash()
		if err != nil || hex.EncodeToString(actual[:]) != item.SHA256 {
			t.Fatalf("intent %s: %v %x != %s", request.Operation, err, actual, item.SHA256)
		}
		decoder := json.NewDecoder(bytes.NewReader(item.Intent))
		decoder.UseNumber()
		var expected any
		if err := decoder.Decode(&expected); err != nil {
			t.Fatal(err)
		}
		hash, err := intent.Hash(expected)
		if err != nil || hash != actual {
			t.Fatal("fixture normalized intent/hash mismatch")
		}
	}
}

func TestFrozenInvalidPayloadsRejectWithStructuredErrors(t *testing.T) {
	data := fixtures(t)
	for _, item := range data.Invalid {
		capability, supported := capabilities[item.Operation]
		if !supported {
			continue
		}
		value := map[string]any{"version": 2, "request_id": "invalid-case", "operation": item.Operation, "payload": item.Payload}
		if capability.Pool {
			value["pool_id"] = "fixture"
		}
		if capability.Mutation {
			value["operation_id"] = "0199dab0-0000-7000-8000-000000000001"
		}
		body, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		_, id, err := Decode(body, data.NowUS)
		if err == nil || id != "invalid-case" {
			t.Fatalf("invalid payload admitted: %s", body)
		}
		wire, ok := err.(*WireError)
		if !ok || wire.Code != "invalid_request" || wire.Retryable {
			t.Fatalf("wrong error: %v", err)
		}
	}
}

func TestDuplicateEscapedKeysUnknownFieldsNullAndMalformedUnicodeAreNeverAccepted(t *testing.T) {
	for _, body := range []string{
		`{"version":2,"request_id":"bad","operation":"ping","payload":{"x":1,"\u0078":2}}`,
		`{"version":2,"request_id":"bad","operation":"ping","payload":{},"unexpected":true}`,
		`{"version":2,"request_id":"bad","operation":"ping","payload":{"x":"\ud800"}}`,
		`{"version":2,"request_id":"bad","operation":"ping","payload":null}`,
	} {
		if _, _, err := Decode([]byte(body), fixtures(t).NowUS); err == nil {
			t.Fatalf("invalid accepted: %s", body)
		}
	}
}
