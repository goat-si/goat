package cli

import (
	"bytes"
	"context"
	"crypto/rand"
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
