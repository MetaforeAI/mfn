// Package storage is the ALM-local MFN-CI2 WAL/checkpoint owner, not a service.
package storage

import (
	"encoding/json"
	"errors"
	"os"
	"sync"
	"sync/atomic"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/secure"
)

const MaxEvents = 1024
const MaxQueueBytes = 64 * 1024 * 1024
const MaxReceipts = 1000000
const SegmentBytes = 64 * 1024 * 1024

var ErrRuntime = errors.New("owner runtime failed")

func (j *Journal) HasFailed() bool { return j.failed.Load() }

type Receipt struct {
	StoreGeneration string `json:"store_generation"`
	WriterEpoch     string `json:"writer_epoch"`
	Sequence        uint64 `json:"sequence"`
	OperationID     string `json:"operation_id"`
	State           string `json:"state"`
}

func (r Receipt) Identity() contracts.ReceiptIdentity {
	return contracts.ReceiptIdentity{StoreGeneration: r.StoreGeneration, WriterEpoch: r.WriterEpoch, Sequence: r.Sequence, OperationID: r.OperationID}
}

func receipt(id contracts.ReceiptIdentity, state string) Receipt {
	return Receipt{id.StoreGeneration, id.WriterEpoch, id.Sequence, id.OperationID, state}
}

type Event struct {
	Receipt    Receipt         `json:"receipt"`
	IntentHash [32]byte        `json:"intent_hash"`
	Payload    json.RawMessage `json:"payload"`
}

type Boundary struct {
	StoreGeneration string `json:"store_generation"`
	Sequence        uint64 `json:"sequence"`
}

type Entry struct {
	Receipt Receipt  `json:"receipt"`
	Hash    [32]byte `json:"hash"`
}

type queued struct {
	event  Event
	frame  []byte
	charge int
}

type Journal struct {
	mu                         sync.Mutex
	disk                       sync.Mutex
	dir                        *secure.Dir
	lock                       *os.File
	file                       *os.File
	root                       Manifest
	generation, epoch          string
	next, sequence             uint64
	queue                      [MaxEvents]*queued
	head, count, events, bytes int
	ledger                     map[string]Entry
	expirations                expiryHeap
	paused, closing, stopped   bool
	lastError                  error
	committed                  atomic.Uint64
	failed                     atomic.Bool
	wake, changed              chan struct{}
	done                       chan struct{}
	config                     Config
	last                       MergeStats
	jobs                       jobWaiter
}

type Config struct {
	Directory               string
	SnapshotRoot            string
	Events, Bytes, Receipts int
	// Phase, when set, is called as a merge reaches each step ("captured", "candidate",
	// "published", "collected"); tests use it to stop the store at that point.
	Phase func(string)
	// Inject, when set, may fail a step on purpose: "published" right after the manifest rename,
	// standing for a failed directory sync. Tests only; nil in production.
	Inject func(string) error
}

func Defaults(directory, root string) Config {
	return Config{Directory: directory, SnapshotRoot: root, Events: MaxEvents, Bytes: MaxQueueBytes, Receipts: MaxReceipts}
}

type Adapter interface {
	Restore(key, value []byte, boundary Boundary) error
	Replay(event Event) error
	Validate() error
	Reduce(rows *Rows, event Event) error
	VerifyRows(rows *Rows, boundary Boundary) error
}

func nowUS() uint64 { return uint64(time.Now().UnixMicro()) }
