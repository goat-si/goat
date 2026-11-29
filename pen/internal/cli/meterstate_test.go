package cli

import (
	"bytes"
	"crypto/rand"
	"fmt"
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

// --meter-state: a missing file starts from zero, the last save writes a private file a later
// relay restores, and a damaged file stops the relay rather than zeroing the counts.
func TestMeterStateIsKeptAcrossRestartsAndADamagedFileStopsTheRelay(t *testing.T) {
	if _, err := parseServe([]string{"--plain", "--listen", "127.0.0.1:0", "--meter-state", "x"}, &bytes.Buffer{}); err == nil {
		t.Fatal("--meter-state without --metered-cap-mib was accepted")
	}
	path := filepath.Join(t.TempDir(), "meter.json")
	c := serveConfig{meterState: path}
	save, err := meterKeeper(c, meteredRelay())
	if err != nil {
		t.Fatal(err)
	}
	save(false)
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("a save with nothing changed wrote the file (%v)", err)
	}
	save(true)
	fi, err := os.Stat(path)
	if err != nil || fi.Mode().Perm() != 0o600 {
		t.Fatalf("final save: %v, mode %v, want a 0600 file", err, fi.Mode().Perm())
	}

	id, _ := ident.Generate(rand.Reader)
	now := time.Now().UTC()
	snap := fmt.Sprintf(`{"v":1,"accounts":{%q:{"month":%q,"day":%d,"used":7,"tokens":5,"refilledMs":1}}}`,
		id.NodeID(), now.Format("2006-01"), now.Unix()/86400)
	if err := os.WriteFile(path, []byte(snap), 0o600); err != nil {
		t.Fatal(err)
	}
	rs := meteredRelay()
	if _, err := meterKeeper(c, rs); err != nil {
		t.Fatal(err)
	}
	// The relay reads the wall clock; a month boundary between the two lines above is the one way this can fail.
	if u, ok := rs.Usage(id.NodeID()); !ok || u.Used != 7 {
		t.Fatalf("restored account %+v (%v), want 7 used", u, ok)
	}

	if err := os.WriteFile(path, []byte(snap[:20]), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := meterKeeper(c, meteredRelay()); err == nil || !strings.Contains(err.Error(), "--meter-state") {
		t.Fatalf("a damaged state file: %v, want the relay to refuse to start", err)
	}
}
