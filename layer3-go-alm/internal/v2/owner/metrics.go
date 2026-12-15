package owner

import (
	"sort"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/protocol"
	"github.com/mfn/layer3_alm/internal/v2/storage"
)

func (e *Engine) health(deadline time.Time) ([]byte, error) {
	journal, err := e.journal.Stats(deadline)
	if err != nil {
		return nil, err
	}
	capabilities := protocol.Capabilities()
	sort.Strings(capabilities)
	writer := !journal.Failed && !journal.Stopped && !journal.Closing
	overdue := e.overdueFor() > 0
	snapshots := !e.schedulerFailed.Load() && !e.snapshotFailed.Load() && !overdue
	runtime := e.InternalFailures.Load() == 0
	blockers := make([]string, 0, 5)
	for _, item := range []struct {
		healthy bool
		reason  string
	}{{writer, "writer_unhealthy"}, {!journal.Paused, "admission_paused"}, {!overdue, "merge_overdue"}, {snapshots, "snapshot_unhealthy"}, {runtime, "runtime_unhealthy"}} {
		if !item.healthy {
			blockers = append(blockers, item.reason)
		}
	}
	return encoded(map[string]any{
		"layer": 3, "protocol_version": 2, "ready": len(blockers) == 0, "recovery_complete": true, "runtime_healthy": runtime,
		"writer_healthy":   writer,
		"admission_paused": journal.Paused, "snapshot_healthy": snapshots,
		"capabilities":          capabilities,
		"internal_capabilities": protocol.InternalCapabilities(),
		"readiness_blockers":    blockers,
	})
}

func (e *Engine) stats(deadline time.Time) ([]byte, error) {
	canonical, err := e.state.Stats(deadline)
	if err != nil {
		return nil, err
	}
	journal, err := e.journal.Stats(deadline)
	if err != nil {
		return nil, err
	}
	durable, err := e.journal.Durable(deadline)
	if err != nil {
		return nil, err
	}
	return encoded(map[string]any{
		"canonical": canonical, "journal": journal,
		"snapshots": e.snapshotStats(durable),
		"runtime":   map[string]uint64{"peer_failures": e.PeerFailures.Load(), "internal_failures": e.InternalFailures.Load(), "rejected_connections": e.RejectedConnections.Load()},
	})
}

// snapshotStats: merge counts, what the checkpoint does not yet cover, and the last merge.
func (e *Engine) snapshotStats(durable storage.Durable) map[string]any {
	last := e.journal.LastMerge()
	return map[string]any{
		"successes": e.snapshotSuccesses.Load(), "failures": e.snapshotFailures.Load(),
		"healthy":       !e.schedulerFailed.Load() && !e.snapshotFailed.Load(),
		"journal_bytes": durable.JournalBytes, "checkpoint_bytes": durable.CheckpointBytes,
		"uncovered_events": durable.Events, "sealed_segments": durable.Segments,
		"merge_due_seconds": e.dueSeconds(), "merge_overdue": e.overdueFor() > 0,
		"last_merge": map[string]uint64{"duration_us": uint64(last.Duration.Microseconds()),
			"copy_us": uint64(last.Copy.Microseconds()), "replay_us": uint64(last.Replay.Microseconds()),
			"verify_us": uint64(last.Verify.Microseconds()),
			"bytes":     last.Bytes, "rows_written": last.Writes, "rows_read": last.Reads},
	}
}

// dueSeconds is how long a merge has been due, or 0.
func (e *Engine) dueSeconds() float64 {
	since := e.dueSince.Load()
	if since == 0 {
		return 0
	}
	return time.Since(time.Unix(0, since)).Seconds()
}
