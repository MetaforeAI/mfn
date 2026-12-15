package owner

import (
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/graph"
	"github.com/mfn/layer3_alm/internal/v2/storage"
	"golang.org/x/sys/unix"
)

// injectDirectoryFsyncFailure attaches strace to this process with an EIO injected into the
// next fsync of the store directory, which is the publication's.
func injectDirectoryFsyncFailure(t *testing.T, dir string, config storage.Config) {
	if err := unix.Prctl(unix.PR_SET_PTRACER, ^uintptr(0), 0, 0, 0); err != nil {
		t.Errorf("prctl: %v", err)
	}
	cmd := exec.Command("strace", "-f", "-qq", "-p", strconv.Itoa(os.Getpid()), "-P", config.Directory,
		"-e", "trace=fsync", "-e", "inject=fsync:error=EIO:when=1", "-o", filepath.Join(dir, "strace.log"))
	if err := cmd.Start(); err != nil {
		t.Errorf("strace: %v", err)
		return
	}
	t.Cleanup(func() { cmd.Process.Kill(); cmd.Wait() })
	time.Sleep(3 * time.Second) // let it attach to every thread
}

// When the directory fsync after the manifest rename fails, the merge keeps the checkpoint the
// on-disk manifest may now name (independent QA, F4, with strace: QA_DIR=<empty 0700 dir>).
func TestAFailedDirectoryFsyncAtPublicationKeepsTheCheckpoint(t *testing.T) {
	dir := os.Getenv("QA_DIR")
	if dir == "" {
		t.Skip("QA_DIR=<empty private dir>; needs strace")
	}
	config := storage.Defaults(filepath.Join(dir, "layer3"), dir)
	var armed atomic.Bool
	config.Phase = func(name string) {
		if name == "candidate" && armed.Load() {
			injectDirectoryFsyncFailure(t, dir, config)
		}
	}
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 30)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	fill(t, e, 30, 5)
	armed.Store(true)
	_, err := e.snapshotForTest(due())
	log, _ := os.ReadFile(filepath.Join(dir, "strace.log"))
	t.Logf("strace log: %q; merge error: %v; writer fenced: %v", strings.TrimSpace(string(log)), err, e.journal.HasFailed())
	if err == nil {
		t.Fatal("the injected fsync error did not reach the merge")
	}
	namedCheckpointOpens(t, config)
}

// namedCheckpointOpens: the checkpoint the on-disk manifest names exists, and a copy of the
// store as the failed process left it opens.
func namedCheckpointOpens(t *testing.T, config storage.Config) {
	t.Helper()
	m := manifestOf(t, config.Directory)
	if _, err := os.Stat(filepath.Join(config.Directory, m.Body.Snapshot.File.Path)); err != nil {
		t.Fatalf("the manifest on disk names %s, which the failed merge deleted: %v", m.Body.Snapshot.File.Path, err)
	}
	reopened, err := assemble(copyStore(t, config, everything), graph.CanonicalBytes, graph.DefaultConfig())
	if err != nil {
		t.Fatalf("a copy of the store the failed publication left does not open: %v", err)
	}
	close(reopened.done)
	reopened.Close(due())
}

// When publication fails after the manifest rename (the seam stands for the directory sync's
// error), the merge fences the writer and keeps the checkpoint the on-disk manifest names; a
// copy of the store as left opens and holds every committed experience.
func TestAFailedPublicationKeepsTheCheckpointTheManifestMayName(t *testing.T) {
	config := configuration(t)
	var armed atomic.Bool
	config.Inject = func(step string) error {
		if step == "published" && armed.CompareAndSwap(true, false) {
			return errors.New("injected: directory sync after the rename")
		}
		return nil
	}
	e := engine(t, config)
	largePool(t, e)
	fill(t, e, 0, 30)
	if _, err := e.snapshotForTest(due()); err != nil {
		t.Fatal(err)
	}
	fill(t, e, 30, 5)
	now := uint64(time.Now().UnixMicro()) + 1_000_000
	expected := mapping(t, e, now, sampled)
	armed.Store(true)
	if _, err := e.snapshotForTest(due()); err == nil || !e.journal.HasFailed() {
		t.Fatalf("the injected failure did not fence the writer: %v", err)
	}
	namedCheckpointOpens(t, config)
	reopened := engine(t, copyStore(t, config, everything))
	if !reflect.DeepEqual(mapping(t, reopened, now, sampled), expected) {
		t.Fatal("the store left by a failed publication lost or changed a committed experience")
	}
}
