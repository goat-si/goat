package daemon

import (
	"context"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func TestAcceptedServiceTrafficUsesActualPath(t *testing.T) {
	for _, direct := range []bool{false, true} {
		name := "relay"
		if direct {
			name = "direct"
		}
		t.Run(name, func(t *testing.T) {
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			rs := relaytest.New()
			defer rs.Close()
			a := directFounder(t, ctx, rs, "a")
			b := joiner(t, ctx, rs, a.invite(t, time.Minute), "b")
			key := newKey(t)
			p := newProgram(t, "goat2", key)
			p.serve()
			register(t, a, "goat2", p.port(), key)
			path, want := rs.URL, rs.URL
			if direct {
				path, want = directURL(a), relay.DirectLabel
			}
			sec, err := openService(t, ctx, []string{path}, b, memberNamed(t, b, "a"), "goat2")
			if err != nil {
				t.Fatal(err)
			}
			defer sec.Close(1000)
			if err := echo(ctx, sec, "hello"); err != nil {
				t.Fatal(err)
			}
			for deadline := time.Now().Add(3 * time.Second); time.Now().Before(deadline); time.Sleep(20 * time.Millisecond) {
				for _, m := range a.ls(t).Members {
					if m.Name == "b" && m.Traffic24h != nil && len(m.Traffic24h.Relays) == 1 {
						got := m.Traffic24h.Relays[0]
						if got.URL == want && got.In == 5 && got.Out == 5 {
							return
						}
					}
				}
			}
			t.Fatal("accepted service traffic was not counted in both directions under its actual path")
		})
	}
}
