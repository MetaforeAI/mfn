package graph

import "github.com/mfn/layer3_alm/internal/v2/contracts"

// FormatVersion is the stored format of every journal effect and checkpoint row: memory
// ids and the links between turns of one session. Format 1 held full memory records and
// format 2 links made from what fired; neither is read.
const FormatVersion = 3

// Journal effects.
type PoolPut struct {
	FormatVersion uint8                `json:"format_version"`
	Kind          string               `json:"kind"`
	PoolID        string               `json:"pool_id"`
	Descriptor    contracts.Descriptor `json:"descriptor"`
}
type PoolDelete struct {
	FormatVersion uint8  `json:"format_version"`
	Kind          string `json:"kind"`
	PoolID        string `json:"pool_id"`
}
type NodeDelete struct {
	FormatVersion uint8  `json:"format_version"`
	Kind          string `json:"kind"`
	PoolID        string `json:"pool_id"`
	MemoryID      string `json:"memory_id"`
}

// Observed is one experience as absolute state: the ids it names, each kept as a node,
// and every link it potentiated as written. Replay never re-potentiates.
type Observed struct {
	FormatVersion uint8    `json:"format_version"`
	Kind          string   `json:"kind"`
	PoolID        string   `json:"pool_id"`
	Nodes         []string `json:"nodes"`
	Links         []Link   `json:"links"`
}

// Checkpoint rows (a pool row is its PoolPut).
type NodeRow struct {
	FormatVersion uint8  `json:"format_version"`
	Kind          string `json:"kind"`
	PoolID        string `json:"pool_id"`
	MemoryID      string `json:"memory_id"`
}
type LinkRow struct {
	FormatVersion uint8  `json:"format_version"`
	Kind          string `json:"kind"`
	PoolID        string `json:"pool_id"`
	Link          Link   `json:"link"`
}

func poolPut(name string, d contracts.Descriptor) PoolPut {
	return PoolPut{FormatVersion, "pool_put", name, d}
}
func poolDelete(name string) PoolDelete { return PoolDelete{FormatVersion, "pool_delete", name} }
func nodeDelete(name, id string) NodeDelete {
	return NodeDelete{FormatVersion, "memory_delete", name, id}
}
func observed(name string, nodes []string, links []Link) Observed {
	return Observed{FormatVersion, "experience_observe", name, nodes, links}
}
func nodeRow(name, id string) NodeRow     { return NodeRow{FormatVersion, "node", name, id} }
func linkRow(name string, l Link) LinkRow { return LinkRow{FormatVersion, "link", name, l} }
