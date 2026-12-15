package intent

import (
	"bytes"
	_ "embed"
	"encoding/hex"
	"encoding/json"
	"math"
	"reflect"
	"strings"
	"testing"
)

//go:embed fixtures.json
var fixtures []byte

func TestCrossLanguageIntentFixtures(t *testing.T) {
	var raw struct {
		Intents []json.RawMessage `json:"intents"`
	}
	if err := json.Unmarshal(fixtures, &raw); err != nil {
		t.Fatal(err)
	}
	for _, item := range raw.Intents {
		var test struct {
			Name     string `json:"name"`
			BytesHex string `json:"bytes_hex"`
			SHA256   string `json:"sha256"`
			Value    any    `json:"value"`
		}
		decoder := json.NewDecoder(bytes.NewReader(item))
		decoder.UseNumber()
		if err := decoder.Decode(&test); err != nil {
			t.Fatal(err)
		}
		encoded, err := Encode(test.Value)
		if err != nil || hex.EncodeToString(encoded) != test.BytesHex {
			t.Fatalf("%s bytes: %v", test.Name, err)
		}
		hash, err := Hash(test.Value)
		if err != nil || hex.EncodeToString(hash[:]) != test.SHA256 {
			t.Fatalf("%s hash: %v", test.Name, err)
		}
	}
}

func TestResponseFixturesPreserveFieldsAndCorrelation(t *testing.T) {
	var raw struct {
		Responses []json.RawMessage `json:"responses"`
	}
	if err := json.Unmarshal(fixtures, &raw); err != nil {
		t.Fatal(err)
	}
	if len(raw.Responses) != 13 {
		t.Fatal("incomplete response/error coverage")
	}
	for _, body := range raw.Responses {
		value := decodeResponse(t, body)
		if value["version"] != json.Number("2") || value["request_id"] != "fixture" {
			t.Fatal("correlation/version lost")
		}
		_, hasError := value["error"]
		if hasError != (value["status"] == "error") {
			t.Fatal("error/status mismatch")
		}
		encoded, err := json.Marshal(value)
		if err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(value, decodeResponse(t, encoded)) {
			t.Fatal("response fields lost")
		}
		if receipts, ok := value["receipts"].([]any); ok {
			for _, receipt := range receipts {
				checkReceipt(t, receipt)
			}
		}
	}
}

func checkReceipt(t *testing.T, receipt any) {
	t.Helper()
	if receipt.(map[string]any)["sequence"] != json.Number("9007199254740993") {
		t.Fatal("sequence lost precision")
	}
}

func decodeResponse(t *testing.T, body []byte) map[string]any {
	t.Helper()
	decoder := json.NewDecoder(bytes.NewReader(body))
	decoder.UseNumber()
	var value map[string]any
	if err := decoder.Decode(&value); err != nil {
		t.Fatal(err)
	}
	return value
}

func TestInvalidValuesFailClosed(t *testing.T) {
	for _, value := range []any{math.NaN(), math.Inf(1), "\xff", strings.Repeat("x", MaxBytes)} {
		if _, err := Encode(value); err == nil {
			t.Fatal("invalid value accepted")
		}
	}
	var deep any
	for i := 0; i < 34; i++ {
		deep = []any{deep}
	}
	if _, err := Encode(deep); err == nil {
		t.Fatal("depth limit ignored")
	}
}

func TestFloat32IsPromotedExactly(t *testing.T) {
	left, _ := Encode(float32(0.1))
	right, _ := Encode(float64(float32(0.1)))
	if !bytes.Equal(left, right) {
		t.Fatal("f32 promotion mismatch")
	}
}
