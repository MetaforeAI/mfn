package storage

import (
	"os"
	"strings"
	"time"

	"github.com/google/uuid"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/secure"
	"golang.org/x/sys/unix"
)

func Open(config Config, adapter Adapter) (*Journal, error) {
	if config.Events < 1 || config.Events > MaxEvents || config.Bytes < 1 || config.Bytes > MaxQueueBytes || config.Receipts < 1 || config.Receipts > MaxReceipts || config.SnapshotRoot == "" {
		return nil, fault.Capacity
	}
	dir, err := secure.Open(config.Directory)
	if err != nil {
		return nil, err
	}
	j := &Journal{dir: dir, config: config, ledger: map[string]Entry{}, wake: make(chan struct{}, 1), changed: make(chan struct{}), done: make(chan struct{})}
	failed := true
	defer func() {
		if failed {
			j.closeFiles()
		}
	}()
	if j.lock, err = dir.Lock("writer.lock"); err != nil {
		return nil, err
	}
	if err = j.loadRoot(); err != nil {
		return nil, err
	}
	j.generation = j.root.Body.StoreGeneration
	j.epoch = uuid.NewString()
	pins, err := j.readPins()
	if err != nil {
		return nil, err
	}
	if err = j.recover(adapter); err != nil {
		return nil, err
	}
	if err = j.reclaim(pins); err != nil {
		return nil, err
	}
	failed = false
	go j.run()
	return j, nil
}

// intentMarker is the whole of intent.v2; a first start killed while writing it leaves a prefix.
const intentMarker = "MFN-CI2\n"

func (j *Journal) loadRoot() error {
	marker, err := j.dir.Read("intent.v2", 8)
	if err == unix.ENOENT {
		return j.initialize()
	}
	if err != nil || !strings.HasPrefix(intentMarker, string(marker)) {
		return fault.Unsupported
	}
	body, err := j.dir.Read("manifest.v2.json", MaxRootBytes)
	if err == unix.ENOENT {
		return j.restartFirstStart()
	}
	if err != nil {
		return err
	}
	if string(marker) != intentMarker {
		return fault.Unsupported
	}
	if decodeRoot(body, &j.root) != nil {
		return fault.Corrupt
	}
	return j.root.validate()
}

func (j *Journal) initialize() error {
	names, err := j.dir.Names()
	if err != nil {
		return err
	}
	for _, name := range names {
		if name != "writer.lock" && !j.strayTemporary(name) {
			return fault.Unsupported
		}
	}
	generation := uuid.NewString()
	marker, err := j.dir.File("intent.v2", true)
	if err != nil {
		return err
	}
	if _, err = marker.Write([]byte(intentMarker)); err == nil {
		err = marker.Sync()
	}
	closeErr := marker.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	file, err := j.newWAL("journal.v2", generation)
	if err != nil {
		return err
	}
	if err := file.Close(); err != nil {
		return err
	}
	return j.install(ManifestBody{2, "MFN-CI2", "layer3", generation, nil, []Segment{}, "journal.v2", 1, []File{}})
}

func (j *Journal) newWAL(name, generation string) (*os.File, error) {
	file, err := j.dir.File(name, true)
	if err != nil {
		return nil, err
	}
	if err := header(file, generation, true); err != nil {
		file.Close()
		return nil, err
	}
	if err := j.dir.Sync(); err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}

func (j *Journal) closeFiles() {
	if j.file != nil {
		j.file.Close()
	}
	if j.lock != nil {
		j.lock.Close()
	}
	if j.dir != nil {
		j.dir.Close()
	}
}

func (j *Journal) Close(deadline time.Time) error {
	if err := j.Shutdown(deadline); err != nil {
		return err
	}
	j.closeFiles()
	return nil
}
