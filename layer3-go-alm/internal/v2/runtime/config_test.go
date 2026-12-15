package runtime

import (
	"os"
	"path/filepath"
	"testing"

	"github.com/mfn/layer3_alm/internal/v2/graph"
)

func privateRoot(t *testing.T) string {
	t.Helper()
	root := t.TempDir()
	if err := os.Chmod(root, 0700); err != nil {
		t.Fatal(err)
	}
	return root
}

func writeConfig(t *testing.T, path, body string, mode os.FileMode) {
	t.Helper()
	if err := os.WriteFile(path, []byte(body), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(path, mode); err != nil {
		t.Fatal(err)
	}
}

func TestGraphConfigFileDefaultsStrictParseAndPrivacy(t *testing.T) {
	if !allowed["MFN_ALM_CONFIG_FILE"] {
		t.Fatal("MFN_ALM_CONFIG_FILE is not admitted")
	}
	if config, err := loadGraphConfig(""); err != nil || config != graph.DefaultConfig() {
		t.Fatalf("unset file must keep the defaults: %v", err)
	}
	root := privateRoot(t)
	path := filepath.Join(root, "alm.json")
	writeConfig(t, path, `{"format_version":2,"neighborhood":{"max_edges_per_node":64},"hebbian":{"half_life_seconds":86400}}`, 0600)
	config, err := loadGraphConfig(path)
	if err != nil || config.Neighborhood.MaxEdgesPerNode != 64 || config.Hebbian.HalfLifeSeconds != 86400 || config.Hebbian.Eta != graph.DefaultConfig().Hebbian.Eta {
		t.Fatalf("private file: %+v %v", config, err)
	}
	// Format 1 and its discovery section served the record-keeping layer: no setting brings them back.
	for _, body := range []string{`{"format_version":1}`, `{"format_version":2,"discovery":{"source":"own"}}`, `{"format_version":2,"discovery":{}}`,
		`{"format_version":2,"hebbian":{"bogus":1}}`, `{"format_version":2,"hebbian":null}`, `{"hebbian":{}}`, `not json`} {
		writeConfig(t, path, body, 0600)
		if _, err := loadGraphConfig(path); err == nil {
			t.Fatalf("accepted %s", body)
		}
	}
	writeConfig(t, path, `{"format_version":2}`, 0644)
	if _, err := loadGraphConfig(path); err == nil {
		t.Fatal("group/world-readable file accepted")
	}
	open := filepath.Join(root, "open")
	if err := os.Mkdir(open, 0755); err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(open, 0755); err != nil {
		t.Fatal(err)
	}
	writeConfig(t, filepath.Join(open, "alm.json"), `{"format_version":2}`, 0600)
	for _, unsafe := range []string{filepath.Join(open, "alm.json"), "relative/alm.json", filepath.Join(root, "absent.json")} {
		if _, err := loadGraphConfig(unsafe); err == nil {
			t.Fatalf("accepted %s", unsafe)
		}
	}
}
