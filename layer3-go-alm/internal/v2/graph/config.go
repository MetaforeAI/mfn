package graph

import (
	"encoding/json"
	"math"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// ConfigFormat is the MFN_ALM_CONFIG_FILE format; format 1 carried discovery settings for
// the record-keeping layer and is refused.
const ConfigFormat = 2

// Config is the ALM graph configuration (MFN_ALM_CONFIG_FILE).
type Config struct {
	FormatVersion uint8              `json:"format_version"`
	Neighborhood  NeighborhoodConfig `json:"neighborhood"`
	Hebbian       HebbianConfig      `json:"hebbian"`
}

type NeighborhoodConfig struct {
	MaxEdgesPerNode uint64 `json:"max_edges_per_node"`
}

// HebbianConfig is the memory model: potentiation rate, lazy decay half-life
// and floor, and the spreading-activation threshold, depth and fanout.
type HebbianConfig struct {
	Eta             float64 `json:"eta"`
	HalfLifeSeconds uint64  `json:"half_life_seconds"`
	Floor           float64 `json:"floor"`
	Threshold       float64 `json:"threshold"`
	MaxDepth        uint64  `json:"max_depth"`
	Fanout          uint64  `json:"fanout"`
}

// MaxConfigBytes bounds the configuration file read.
const MaxConfigBytes = 64 * 1024

// The first hop scans direct evidence from every seed; fanout bounds later hops.
const (
	maxSpreadDepth  = 3
	maxSpreadFanout = 16
)

func DefaultConfig() Config {
	return Config{
		FormatVersion: ConfigFormat,
		Neighborhood:  NeighborhoodConfig{MaxEdgesPerNode: 4096},
		Hebbian:       HebbianConfig{Eta: .2, HalfLifeSeconds: 2592000, Floor: .1, Threshold: .02, MaxDepth: 2, Fanout: 8},
	}
}

// ParseConfig decodes strict JSON: unknown fields and nulls are refused, format_version
// is required and absent sections or fields keep their defaults.
func ParseConfig(body []byte) (Config, error) {
	config := DefaultConfig()
	if len(body) > MaxConfigBytes || jsonx.Decode(body, &config, false) != nil {
		return Config{}, fault.Unsafe
	}
	var present map[string]json.RawMessage
	if json.Unmarshal(body, &present) != nil || present["format_version"] == nil {
		return Config{}, fault.Unsafe
	}
	if err := config.Validate(); err != nil {
		return Config{}, err
	}
	return config, nil
}

func (c Config) Validate() error {
	if c.FormatVersion != ConfigFormat || c.Neighborhood.MaxEdgesPerNode == 0 {
		return fault.Unsafe
	}
	return c.Hebbian.validate()
}

func (h HebbianConfig) validate() error {
	if !within(h.Eta, 0, 1) || h.Eta == 0 || h.HalfLifeSeconds == 0 {
		return fault.Unsafe
	}
	if !within(h.Floor, 0, 1) || h.Floor == 0 || h.Floor == 1 || !within(h.Threshold, 0, math.MaxFloat64) {
		return fault.Unsafe
	}
	if h.MaxDepth == 0 || h.MaxDepth > maxSpreadDepth || h.Fanout == 0 || h.Fanout > maxSpreadFanout {
		return fault.Unsafe
	}
	return nil
}

func within(value, minimum, maximum float64) bool {
	return !math.IsNaN(value) && value >= minimum && value <= maximum
}
