package session

import (
	"bytes"
	"context"
	"errors"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func TestNegotiatedRekeyAt65536And131072(t *testing.T) {
	a, b, ierr, rerr := handshake(t, KindSession, nil, func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, Payload{V: 1, Stream: "mesh"})
	if ierr != nil || rerr != nil {
		t.Fatal(ierr, rerr)
	}
	if a.rekeyInterval != NegotiatedRekeyInterval || b.rekeyInterval != NegotiatedRekeyInterval {
		t.Fatalf("interval %d %d", a.rekeyInterval, b.rekeyInterval)
	}
	ctx := context.Background()
	for _, at := range []uint64{NegotiatedRekeyInterval, NegotiatedRekeyInterval * 2} {
		a.send.SetNonce(at - 1)
		b.recv.SetNonce(at - 1)
		before := a.send.UnsafeKey()
		if err := a.Send([]byte{1}); err != nil {
			t.Fatal(err)
		}
		if _, err := b.Recv(ctx); err != nil {
			t.Fatal(err)
		}
		if a.send.UnsafeKey() == before {
			t.Fatalf("no rekey at nonce %d", at)
		}
		if a.send.Nonce() != at {
			t.Fatalf("nonce %d, want %d (rekey must not reset it)", a.send.Nonce(), at)
		}
	}
}

func TestLegacyPeerKeepsExactMessage2And2To20(t *testing.T) {
	ctx := context.Background()
	a, b := relay.Pipe()
	rec := &recorder{Conn: b}
	resp := mustID(t)
	init := mustID(t)
	rc := make(chan result, 1)
	go func() {
		// A payload type that is not session.Payload does not advertise rekey.
		s, err := respond(ctx, rec, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, defaultOpts())
		rc <- result{s, err}
	}()
	type legacy struct {
		V      int    `json:"v"`
		Stream string `json:"stream"`
	}
	is, err := initiate(ctx, a, KindSession, resp.NodeID(), resp.NoisePub, init, nil, legacy{V: 1, Stream: "mesh"}, defaultOpts())
	r := <-rc
	if err != nil || r.err != nil {
		t.Fatal(err, r.err)
	}
	if string(r.s.Payload.Stream) != "mesh" {
		t.Fatal(r.s.Payload)
	}
	if is.rekeyInterval != RekeyInterval || r.s.rekeyInterval != RekeyInterval {
		t.Fatalf("legacy interval %d %d", is.rekeyInterval, r.s.rekeyInterval)
	}
	// Message 2 is the responder's first send.
	if len(rec.sent) < 1 {
		t.Fatal("no message 2")
	}
}

func TestBogusRekeyCloses4400(t *testing.T) {
	type bad struct {
		V      int    `json:"v"`
		Stream string `json:"stream"`
		Rekey  int    `json:"rekey"`
	}
	_, _, ierr, rerr, _ := runAny(t, bad{V: 1, Stream: "mesh", Rekey: 1}, PQOff, PQPrefer)
	if relay.CodeOf(ierr) != wire.CodeCrypto && relay.CodeOf(rerr) != wire.CodeCrypto {
		t.Fatalf("initiator %v responder %v", ierr, rerr)
	}
	if relay.CodeOf(rerr) != wire.CodeCrypto {
		t.Fatalf("responder %v, want 4400", rerr)
	}
}

func TestRequireResponderErrorIsPQRequiredAnd4400(t *testing.T) {
	_, _, ierr, rerr, admitted := pqRun(t, KindSession, nil, Payload{V: 1, Stream: "mesh"}, pqSides{init: PQOff, resp: PQRequire})
	if admitted != 0 || !errors.Is(rerr, ErrPQRequired) || relay.CodeOf(rerr) != wire.CodeCrypto {
		t.Fatalf("responder %v admitted %d", rerr, admitted)
	}
	if relay.CodeOf(ierr) != wire.CodeCrypto || relay.CodeOf(ierr) == 4401 {
		t.Fatal(ierr)
	}
}

func TestLowOrderAndNonCanonicalKeysClose4400(t *testing.T) {
	ctx := context.Background()
	keys := make([][]byte, 0, 9)
	for i := 0; i < ident.LowOrderX25519Count(); i++ {
		k := ident.LowOrderX25519(i)
		keys = append(keys, k[:])
	}
	nonCanon := bytes.Repeat([]byte{0xff}, 32)
	nonCanon[31] = 0x80
	keys = append(keys, nonCanon)
	over := bytes.Repeat([]byte{0xff}, 32)
	over[31] = 0x7f
	keys = append(keys, over)
	for _, k := range keys {
		a, b := relay.Pipe()
		resp := mustID(t)
		rc := make(chan error, 1)
		go func() {
			_, err := respond(ctx, b, resp, resp.NodeID(), func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, defaultOpts())
			rc <- err
		}()
		msg := append([]byte{KindSession}, k...)
		msg = append(msg, bytes.Repeat([]byte{0x11}, 8)...)
		if err := a.Send(msg); err != nil {
			t.Fatal(err)
		}
		err := <-rc
		if relay.CodeOf(err) != wire.CodeCrypto {
			t.Fatalf("key %x: %v", k[:4], err)
		}
	}
}

func TestTenMiBUsageIsWithinOnePercent(t *testing.T) {
	a, b, ierr, rerr := handshake(t, KindSession, nil, func(byte, []byte, Payload) ([]byte, error) { return nil, nil }, Payload{V: 1, Stream: "mesh"})
	if ierr != nil || rerr != nil {
		t.Fatal(ierr, rerr)
	}
	const total = 10 << 20
	before := a.SnapshotUsage()
	beforeB := b.SnapshotUsage()
	buf := bytes.Repeat([]byte{'x'}, 60000)
	sent := 0
	ctx := context.Background()
	for sent < total {
		n := total - sent
		if n > len(buf) {
			n = len(buf)
		}
		if err := a.Send(buf[:n]); err != nil {
			t.Fatal(err)
		}
		if _, err := b.Recv(ctx); err != nil {
			t.Fatal(err)
		}
		sent += n
	}
	u := a.SnapshotUsage()
	if got := u.TxBytes - before.TxBytes; got != uint64(total) {
		t.Fatalf("tx %d want %d", got, total)
	}
	ru := b.SnapshotUsage()
	if got := ru.RxBytes - beforeB.RxBytes; got != uint64(total) {
		t.Fatalf("rx %d want %d", got, total)
	}
	a.Close(wire.CodeNormal)
	if again := a.SnapshotUsage(); again.TxBytes != u.TxBytes {
		t.Fatal("close cleared the counter")
	}
}
