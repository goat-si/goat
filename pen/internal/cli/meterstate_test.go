package cli

import (
	"bytes"
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

func meteredRelay() *relayserver.Server {
	rs := relayserver.New(relayserver.DefaultLimits())
	rs.Meter = relayserver.Meter{Cap: 1 << 20}
	return rs
}

// --meter-state: the relay writes the file as it starts (so a path it cannot write stops it now),
// rewrites it only when something changed or at the end, restores it on the next start, and
// refuses to start from a damaged file rather than zeroing the counts.
func TestMeterStateIsKeptAcrossRestartsAndABadFileStopsTheRelay(t *testing.T) {
	if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--meter-state", "x"}, &bytes.Buffer{}); err == nil {
		t.Fatal("--meter-state without --metered-cap-mib was accepted")
	}
	dir := t.TempDir()
	if _, err := meterKeeper(serveConfig{meterState: filepath.Join(dir, "missing", "meter.json")}, meteredRelay()); err == nil {
		t.Fatal("a state file the relay cannot write did not stop it")
	}
	path := filepath.Join(dir, "meter.json")
	c := serveConfig{meterState: path}
	save, err := meterKeeper(c, meteredRelay())
	if err != nil {
		t.Fatal(err)
	}
	fi, err := os.Stat(path)
	if err != nil || fi.Mode().Perm() != 0o600 {
		t.Fatalf("start: %v, want a 0600 file", err)
	}
	os.Remove(path)
	if err := save(false); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("a save with nothing changed wrote the file (%v)", err)
	}
	if err := save(true); err != nil {
		t.Fatal(err)
	}
	if b, _ := os.ReadFile(path); string(b) != "{\"v\":2,\"accounts\":[]}\n" {
		t.Fatalf("final save wrote %q", b)
	}

	id, _ := ident.Generate(rand.Reader)
	now := time.Now().UTC()
	snap := fmt.Sprintf(`{"v":2,"accounts":[{"id":%q,"month":%q,"day":%d,"used":7,"tokens":5,"refilledMs":1}]}`,
		id.NodeID(), now.Format("2006-01"), now.Unix()/86400)
	if err := os.WriteFile(path, []byte(snap), 0o600); err != nil {
		t.Fatal(err)
	}
	rs := meteredRelay()
	if _, err := meterKeeper(c, rs); err != nil {
		t.Fatal(err)
	}
	// The relay reads the wall clock; a month boundary between the two reads above is the one way this can fail.
	if u, ok := rs.Usage(id.NodeID()); !ok || u.Used != 7 {
		t.Fatalf("restored account %+v (%v), want 7 used", u, ok)
	}
	if err := os.WriteFile(path, []byte(snap[:20]), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := meterKeeper(c, meteredRelay()); err == nil || !strings.Contains(err.Error(), "--meter-state") {
		t.Fatalf("a damaged state file: %v, want the relay to refuse to start", err)
	}
	var log bytes.Buffer
	if _, err := meterKeeper(serveConfig{meter: relayserver.Meter{Cap: 1}, trafficLog: &log}, meteredRelay()); err != nil ||
		!strings.Contains(log.String(), "without --meter-state") {
		t.Fatalf("metering without a state file: %v, log %q", err, log.String())
	}
}

// serve returns only after the final save, and reports a final save that failed.
func TestServeSavesTheMeterLastAndReportsAFailedFinalSave(t *testing.T) {
	run := func(t *testing.T, dir string, broken bool) error {
		path := filepath.Join(dir, "meter.json")
		c, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--metered-cap-mib", "1", "--meter-state", path}, &bytes.Buffer{})
		if err != nil {
			t.Fatal(err)
		}
		c.trafficLog = &bytes.Buffer{}
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		ready := make(chan struct{})
		done := make(chan error, 1)
		go func() { done <- serveOn(ctx, c, ln, func(string) { close(ready) }, relayserver.Hooks{}) }()
		<-ready
		os.Remove(path)
		if broken {
			os.Chmod(dir, 0o500)
			t.Cleanup(func() { os.Chmod(dir, 0o700) })
		}
		cancel()
		err = <-done
		if !broken {
			if _, serr := os.Stat(path); serr != nil {
				t.Fatalf("serve returned before its final save: %v", serr)
			}
		}
		return err
	}
	if err := run(t, t.TempDir(), false); err != nil {
		t.Fatal(err)
	}
	if os.Geteuid() == 0 {
		t.Skip("root writes into a read-only folder")
	}
	if err := run(t, t.TempDir(), true); err == nil || !strings.Contains(err.Error(), "not saved at shutdown") {
		t.Fatalf("a final save that failed: %v, want an error", err)
	}
}

// A save that failed is retried by the next one even when nothing was charged in between.
func TestAFailedMeterSaveIsRetried(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root writes into a read-only folder")
	}
	dir := t.TempDir()
	path := filepath.Join(dir, "meter.json")
	save, err := meterKeeper(serveConfig{meterState: path}, meteredRelay())
	if err != nil {
		t.Fatal(err)
	}
	os.Remove(path)
	os.Chmod(dir, 0o500)
	t.Cleanup(func() { os.Chmod(dir, 0o700) })
	if err := save(true); err == nil {
		t.Fatal("a save into a read-only folder succeeded")
	}
	os.Chmod(dir, 0o700)
	if err := save(false); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("the next save did not retry the failed one: %v", err)
	}
}

// failingListener fails Accept once fail is closed, as a listener whose socket broke.
type failingListener struct {
	net.Listener
	fail chan struct{}
}

func (l failingListener) Accept() (net.Conn, error) {
	<-l.fail
	return nil, errors.New("listener broke")
}

// When Serve fails for another reason than a shutdown, serve still runs the final save and
// reports the failure.
func TestServeSavesTheMeterWhenServeFails(t *testing.T) {
	path := filepath.Join(t.TempDir(), "meter.json")
	c, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--metered-cap-mib", "1", "--meter-state", path}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	c.trafficLog = &bytes.Buffer{}
	inner, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer inner.Close()
	ln := failingListener{inner, make(chan struct{})}
	err = serveOn(context.Background(), c, ln, func(string) {
		os.Remove(path)
		close(ln.fail)
	}, relayserver.Hooks{})
	if err == nil || !strings.Contains(err.Error(), "listener broke") {
		t.Fatalf("serve: %v, want the listener's error", err)
	}
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("no final save after Serve failed: %v", err)
	}
}

// The stale temp cleanup removes only this state file's own temporary files, whatever characters
// the path holds (review P3: a glob built from the path matched other folders' and relays' files).
func TestStaleTempCleanupRemovesOnlyItsOwnTempFiles(t *testing.T) {
	root := t.TempDir()
	dir := filepath.Join(root, "relay[1]")
	other := filepath.Join(root, "relay1")
	for _, d := range []string{dir, other} {
		if err := os.Mkdir(d, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	path := filepath.Join(dir, "m[x].json")
	mine := filepath.Join(dir, ".m[x].json.tmp12345")
	keep := []string{
		filepath.Join(other, ".mx.json.tmp12345"), // another folder the glob matched
		filepath.Join(dir, ".mx.json.tmp12345"),   // another relay's temp file the glob matched
		filepath.Join(dir, ".m[x].json.tmp12a"),   // not a CreateTemp name
		filepath.Join(dir, ".m[x].json.tmp"),
	}
	for _, f := range append([]string{mine}, keep...) {
		if err := os.WriteFile(f, nil, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	removeStaleTemps(path)
	if _, err := os.Stat(mine); !os.IsNotExist(err) {
		t.Fatalf("its own stale temp file is still there (%v)", err)
	}
	for _, f := range keep {
		if _, err := os.Stat(f); err != nil {
			t.Fatalf("%s was removed: %v", f, err)
		}
	}
}

// When Serve fails and the final save fails too, serve reports both (review P3).
func TestServeReportsBothAServeFailureAndAFailedFinalSave(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root writes into a read-only folder")
	}
	dir := t.TempDir()
	path := filepath.Join(dir, "meter.json")
	c, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--metered-cap-mib", "1", "--meter-state", path}, &bytes.Buffer{})
	if err != nil {
		t.Fatal(err)
	}
	c.trafficLog = &bytes.Buffer{}
	inner, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer inner.Close()
	ln := failingListener{inner, make(chan struct{})}
	t.Cleanup(func() { os.Chmod(dir, 0o700) })
	err = serveOn(context.Background(), c, ln, func(string) {
		os.Chmod(dir, 0o500)
		close(ln.fail)
	}, relayserver.Hooks{})
	if err == nil || !strings.Contains(err.Error(), "listener broke") || !strings.Contains(err.Error(), "not saved at shutdown") {
		t.Fatalf("serve: %v, want the listener's error and the failed final save", err)
	}
}

func TestMeterKeeperRestoresNonNodeAccountIDs(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "meter.json")
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Now().UTC()
	acctID := "acct_owner_42"
	snap := fmt.Sprintf(
		`{"v":2,"accounts":[{"id":%q,"month":%q,"day":%d,"used":7,"tokens":5,"refilledMs":1},{"id":%q,"month":%q,"day":%d,"used":19,"tokens":11,"refilledMs":1}]}`,
		id.NodeID(), now.Format("2006-01"), now.Unix()/86400,
		acctID, now.Format("2006-01"), now.Unix()/86400,
	)
	if err := os.WriteFile(path, []byte(snap), 0o600); err != nil {
		t.Fatal(err)
	}
	rs := meteredRelay()
	save, err := meterKeeper(serveConfig{meterState: path}, rs)
	if err != nil {
		t.Fatalf("meterKeeper failed on valid non-NodeID accountId: %v", err)
	}
	if u, ok := rs.Usage(id.NodeID()); !ok || u.Used != 7 {
		t.Fatalf("node usage = %+v (%v), want used=7", u, ok)
	}
	if u, ok := rs.Usage(acctID); !ok || u.Used != 19 {
		t.Fatalf("account usage = %+v (%v), want used=19", u, ok)
	}
	if err := save(true); err != nil {
		t.Fatalf("final save: %v", err)
	}
	rs2 := meteredRelay()
	if _, err := meterKeeper(serveConfig{meterState: path}, rs2); err != nil {
		t.Fatalf("second meterKeeper reload: %v", err)
	}
	if u, ok := rs2.Usage(acctID); !ok || u.Used != 19 {
		t.Fatalf("reloaded account usage = %+v (%v), want used=19", u, ok)
	}
}
