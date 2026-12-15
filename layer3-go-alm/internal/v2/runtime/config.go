// Package runtime owns the private, bounded ALM native process boundary.
package runtime

import (
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

type Config struct {
	Data, Runtime string
	Graph         graph.Config
}

// ALM validates its own values and only recognizes shared settings used by other processes.
var allowed = map[string]bool{
	"MFN_DATA_DIR": true, "MFN_RUNTIME_DIR": true, "MFN_ALM_CONFIG_FILE": true,
	"MFN_AUTH_TOKEN_FILE": false, "MFN_API_BIND": false, "MFN_API_PORT": false,
	"MFN_CORS_ORIGINS": false, "MFN_CONTAINER_NETWORK": false, "MFN_CONTROL_CHECKPOINT_DEADLINE_SECONDS": false,
}

func Load() (Config, error) {
	for _, entry := range os.Environ() {
		key, value, _ := strings.Cut(entry, "=")
		owned, known := allowed[key]
		if strings.HasPrefix(key, "MFN_") && (!known || owned && !utf8.ValidString(value)) {
			return Config{}, fault.Unsafe
		}
	}
	c := Config{Data: os.Getenv("MFN_DATA_DIR"), Runtime: os.Getenv("MFN_RUNTIME_DIR")}
	for _, path := range []string{c.Data, c.Runtime} {
		dir, err := secure.Open(path)
		if err != nil {
			return Config{}, err
		}
		dir.Close()
	}
	graphConfig, err := loadGraphConfig(os.Getenv("MFN_ALM_CONFIG_FILE"))
	if err != nil {
		return Config{}, err
	}
	c.Graph = graphConfig
	return c, nil
}

// readPrivate reads an owner-only regular file below a private directory.
func readPrivate(path string, maximum int64) ([]byte, error) {
	if !filepath.IsAbs(path) || len(path) > 4096 {
		return nil, fault.Unsafe
	}
	dir, err := secure.Open(filepath.Dir(path))
	if err != nil {
		return nil, err
	}
	defer dir.Close()
	return dir.Read(filepath.Base(path), maximum)
}

// loadGraphConfig: unset is the defaults; a named file must be private and valid.
func loadGraphConfig(path string) (graph.Config, error) {
	if path == "" {
		return graph.DefaultConfig(), nil
	}
	body, err := readPrivate(path, graph.MaxConfigBytes)
	if err != nil {
		return graph.Config{}, err
	}
	return graph.ParseConfig(body)
}
