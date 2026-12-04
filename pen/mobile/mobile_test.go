package mobile

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// fakeNode answers on a test relay as a node whose program "goat2" echoes: a service-pair handshake with the invite's
// psk, and afterwards plain sessions from the paired key only. It reports each pairing's handshake hash.
func fakeNode(t *testing.T, ctx context.Context, rs *relaytest.Server, secret []byte) (*ident.Identity, chan []byte) {
	t.Helper()
	node, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	up := relay.NewUplink(rs.URL, node)
	go up.Run(ctx)
	if err := rs.WaitOnline(ctx, node.NodeID()); err != nil {
		t.Fatal(err)
	}
	psk, err := session.ServicePSK(secret, node.NodeID(), node.NoisePub, "goat2")
	if err != nil {
		t.Fatal(err)
	}
	inviteID := session.ServiceInviteID(secret)
	hashes := make(chan []byte, 4)
	var paired []byte
	go func() {
		for {
			conn, err := up.Accept(ctx)
			if err != nil {
				return
			}
			go func() {
				sec, err := session.Respond(ctx, conn, node, node.NodeID(), func(kind byte, remote []byte, p session.Payload) ([]byte, error) {
					switch {
					case kind == session.KindJoin && p.Stream == "service-pair" && p.Invite == inviteID && p.Name == "goat2":
						paired = append([]byte(nil), remote...)
						return psk, nil
					case kind == session.KindSession && p.Stream == "service" && bytes.Equal(remote, paired):
						return nil, nil
					}
					return nil, &relay.CloseError{Code: wire.CodeNotAdmitted}
				})
				if err != nil {
					return
				}
				if sec.Kind == session.KindJoin {
					hashes <- sec.HandshakeHash
				}
				switch sec.Payload.Name {
				case "greet": // says hi and finishes at once, never waiting for the phone's side
					stream.Splice(ctx, sec, strings.NewReader("hi"), io.Discard, nil)
				case "flood": // sends far more than the phone queues, then the session is cut
					go func() {
						time.Sleep(100 * time.Millisecond)
						sec.Close(wire.CodeOffline)
					}()
					stream.Splice(ctx, sec, bytes.NewReader(make([]byte, 8<<20)), io.Discard, nil)
				case "overcap": // closes immediately with relay metering OverCap (4430)
					_ = sec.Close(wire.CodeOverCap)
				default:
					r, w := io.Pipe()
					stream.Splice(ctx, sec, r, w, w.Close) // echo
				}
			}()
		}
	}()
	return node, hashes
}

func roundTrip(t *testing.T, s *Stream, msg string) {
	t.Helper()
	if err := s.Send([]byte(msg)); err != nil {
		t.Fatal(err)
	}
	if err := s.CloseWrite(); err != nil {
		t.Fatal(err)
	}
	var got []byte
	for {
		b, err := s.Recv()
		if err != nil {
			if err != io.EOF {
				t.Fatalf("recv: %v", err)
			}
			break
		}
		got = append(got, b...)
	}
	if string(got) != msg {
		t.Fatalf("echo %q, want %q", got, msg)
	}
}

// A phone pairs from an invite secret (its code matches the node's), then dials the service as the paired key; an
// unpaired key is refused.
func TestPairThenDial(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	rs := relaytest.New()
	defer rs.Close()
	secret := make([]byte, 32)
	rand.Read(secret)
	nodeID, hashes := fakeNode(t, ctx, rs, secret)
	node, err := NewNode(nodeID.NodeID(), ident.B64.EncodeToString(nodeID.NoisePub), rs.URL+"\n")
	if err != nil {
		t.Fatal(err)
	}
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	// The keychain round trip.
	if phone, err = IdentityFromSecret(phone.Secret()); err != nil {
		t.Fatal(err)
	}
	s, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	h := <-hashes
	if want := session.PairCode(session.PairSAS(h)); s.Code() != want || len(s.Code()) != 6 {
		t.Fatalf("phone code %q, node code %q", s.Code(), want)
	}
	if got := s.HandshakeHash(); !bytes.Equal(got, h) || len(got) != 32 {
		t.Fatalf("phone handshake hash %x, node %x", got, h)
	}
	roundTrip(t, s, "paired")
	s.Close()

	// A client that keeps only the Noise key (GOAT 1's pairingFlow) is the same listed client.
	fromNoise, err := IdentityFromNoiseKey(phone.Secret()[32:])
	if err != nil || fromNoise.NoisePub() != phone.NoisePub() {
		t.Fatalf("identity from the Noise key: %v, %v", fromNoise, err)
	}
	d, err := Dial(fromNoise, node, "goat2", 10000)
	if err != nil {
		t.Fatal(err)
	}
	if d.Code() != "" {
		t.Fatalf("a dial has code %q", d.Code())
	}
	roundTrip(t, d, "listed")
	d.Close()

	stranger, _ := NewIdentity()
	if _, err := Dial(stranger, node, "goat2", 10000); err == nil {
		t.Fatal("an unpaired key was let in")
	}
	if _, err := Pair(phone, node, "goat2", make([]byte, 32), 10000); err == nil {
		t.Fatal("a wrong invite secret paired")
	}
}

func TestNodeAndIdentityInputs(t *testing.T) {
	// A bind script proves its -X flag took: PEN_TEST_CHANNEL names the channel this test binary was linked for.
	if want, ok := os.LookupEnv("PEN_TEST_CHANNEL"); ok && Channel() != want {
		t.Fatalf("Channel %q, linked for %q", Channel(), want)
	}
	if _, err := NewNode("bad", "x", "http://r"); err == nil {
		t.Fatal("a bad node id was taken")
	}
	if _, err := IdentityFromSecret(make([]byte, 10)); err == nil {
		t.Fatal("a short secret was taken")
	}
	if _, err := IdentityFromNoiseKey(make([]byte, 31)); err == nil {
		t.Fatal("a short Noise key was taken")
	}
	key := make([]byte, 32)
	rand.Read(key)
	a, errA := IdentityFromNoiseKey(key)
	b, errB := IdentityFromNoiseKey(key)
	if errA != nil || errB != nil || !bytes.Equal(a.Secret(), b.Secret()) || !bytes.Equal(a.Secret()[32:], key) {
		t.Fatal("one Noise key gave two identities")
	}
	// A fixed vector: a phone keychain holding only the Noise key must rebuild the same Secret after any upgrade.
	fixed := make([]byte, 32)
	for i := range fixed {
		fixed[i] = byte(i)
	}
	v, err := IdentityFromNoiseKey(fixed)
	if err != nil || hex.EncodeToString(v.Secret()[:32]) != "7a2c035e882cbadb94c687596d072773cdfc67394fc40b17bf320a5399acdcbc" ||
		v.NoisePub() != "j0DFrbaPJWJK5bIU6nZ6bslNgp09e14a0bpvPiE4KF8" {
		t.Fatalf("identity from key 00..1f: signing seed %x, noisePub %s, %v", v.Secret()[:32], v.NoisePub(), err)
	}
}

// pairedPhone pairs a fresh phone with a fake node and returns both ends.
func pairedPhone(t *testing.T, ctx context.Context) (*Identity, *Node) {
	t.Helper()
	rs := relaytest.New()
	t.Cleanup(rs.Close)
	secret := make([]byte, 32)
	rand.Read(secret)
	nid, _ := fakeNode(t, ctx, rs, secret)
	node, err := NewNode(nid.NodeID(), ident.B64.EncodeToString(nid.NoisePub), rs.URL)
	if err != nil {
		t.Fatal(err)
	}
	phone, _ := NewIdentity()
	s, err := Pair(phone, node, "goat2", secret, 10000)
	if err != nil {
		t.Fatal(err)
	}
	s.Close()
	return phone, node
}

// A program that finishes its output ends Recv at once, while this side still has its own side open.
func TestRecvEndsWhenTheProgramFinishesFirst(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	phone, node := pairedPhone(t, ctx)
	s, err := Dial(phone, node, "greet", 10000)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	got := make(chan string, 1)
	go func() {
		var b []byte
		for {
			p, err := s.Recv()
			if err != nil {
				got <- string(b) + "|" + err.Error()
				return
			}
			b = append(b, p...)
		}
	}()
	select {
	case g := <-got:
		if g != "hi|EOF" {
			t.Fatalf("recv %q, want hi then EOF", g)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("Recv still waits after the program finished (this side never closed its write)")
	}
}

// A session cut while the phone is not reading ends Recv with an error, never a panic.
func TestACutSessionWhileNotReadingEndsRecvCleanly(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	phone, node := pairedPhone(t, ctx)
	s, err := Dial(phone, node, "flood", 10000)
	if err != nil {
		t.Fatal(err)
	}
	time.Sleep(400 * time.Millisecond) // the queue fills and the session is cut meanwhile
	for {
		if _, err := s.Recv(); err != nil {
			break
		}
	}
	// Nothing follows the end: later reads keep answering the end, never more bytes.
	for range 5 {
		time.Sleep(20 * time.Millisecond)
		if b, err := s.Recv(); err == nil {
			t.Fatalf("Recv gave %d bytes after it had answered the end", len(b))
		}
	}
	s.Close()
}

func TestOverCap4430ClassificationAndStreamError(t *testing.T) {
	explained := explain(&relay.CloseError{Code: wire.CodeOverCap})
	if !IsOverCap(explained) {
		t.Fatalf("explain(4430) not classified as OverCap: %v", explained)
	}
	var overCap *OverCapError
	if !errors.As(explained, &overCap) {
		t.Fatalf("explain(4430) = %T (%v), want *OverCapError", explained, explained)
	}
	if overCap.Code != RelayCloseCodeOverCap || RelayCloseCodeOverCap != 4430 {
		t.Fatalf("OverCapError.Code = %d, want 4430", overCap.Code)
	}
	if overCap.ErrorCode != OverCapErrorCode || !strings.HasPrefix(explained.Error(), OverCapErrorCode+": ") {
		t.Fatalf("OverCapError.ErrorCode = %q, Error() = %q", overCap.ErrorCode, explained.Error())
	}
	if overCap.RetryAfterMs <= 0 {
		t.Fatalf("OverCapError.RetryAfterMs = %d, want > 0", overCap.RetryAfterMs)
	}
	if relay.CodeOf(explained) != wire.CodeOverCap {
		t.Fatalf("relay.CodeOf(explained) = %d, want %d", relay.CodeOf(explained), wire.CodeOverCap)
	}

	// Active stream closed with 4430 also surfaces a typed OverCapError from Recv.
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	phone, node := pairedPhone(t, ctx)
	s, err := Dial(phone, node, "overcap", 10000)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	_, err = s.Recv()
	if err == nil {
		t.Fatal("expected OverCap error from Recv, got nil")
	}
	if !IsOverCap(err) {
		t.Fatalf("Recv error not classified as OverCap: %v", err)
	}
	var recvOverCap *OverCapError
	if !errors.As(err, &recvOverCap) || recvOverCap.Code != 4430 || recvOverCap.ErrorCode != OverCapErrorCode {
		t.Fatalf("Recv error = %T (%v), want *OverCapError(4430)", err, err)
	}
}

func TestExplainPreservesCloseCodesAndHandlesOverCap4430(t *testing.T) {
	t.Run("over cap 4430", func(t *testing.T) {
		raw := &relay.CloseError{Code: wire.CodeOverCap}
		got := explain(raw)
		if relay.CodeOf(got) != wire.CodeOverCap {
			t.Fatalf("relay.CodeOf(explain(4430)) = %d, want %d", relay.CodeOf(got), wire.CodeOverCap)
		}
		if RelayCloseCode(got) != CloseCodeOverCap || CloseCodeOverCap != 4430 {
			t.Fatalf("RelayCloseCode(explain(4430)) = %d, want 4430", RelayCloseCode(got))
		}
		if !errors.Is(got, ErrRelayOverCap) || !IsOverCap(got) {
			t.Fatalf("explain(4430) does not match ErrRelayOverCap / IsOverCap: %v", got)
		}
		msg := got.Error()
		if !strings.HasPrefix(msg, OverCapErrorCode+": ") || !strings.Contains(msg, "4430") || !strings.Contains(msg, "control") {
			t.Fatalf("explain(4430) message = %q, want clear 4430 + control session explanation", msg)
		}
	})

	t.Run("not admitted 4401 preserves code and sentinel", func(t *testing.T) {
		raw := &relay.CloseError{Code: wire.CodeNotAdmitted}
		got := explain(raw)
		if relay.CodeOf(got) != wire.CodeNotAdmitted || RelayCloseCode(got) != CloseCodeNotAdmitted {
			t.Fatalf("code mismatch: relay=%d exported=%d", relay.CodeOf(got), RelayCloseCode(got))
		}
		if !errors.Is(got, ErrNotAdmitted) {
			t.Fatalf("explain(4401) does not match ErrNotAdmitted: %v", got)
		}
		if !strings.HasPrefix(got.Error(), "the node refused this phone (4401)") {
			t.Fatalf("unexpected 4401 message: %q", got.Error())
		}
	})

	t.Run("busy 4429 keeps its code and is never the 4401 refusal", func(t *testing.T) {
		raw := &relay.CloseError{Code: wire.CodeCaps}
		got := explain(raw)
		if relay.CodeOf(got) != wire.CodeCaps || RelayCloseCode(got) != CloseCodeBusy || CloseCodeBusy != 4429 {
			t.Fatalf("code mismatch: relay=%d exported=%d", relay.CodeOf(got), RelayCloseCode(got))
		}
		if !errors.Is(got, ErrNodeBusy) || errors.Is(got, ErrNotAdmitted) {
			t.Fatalf("explain(4429) = %v, want ErrNodeBusy and not ErrNotAdmitted", got)
		}
		if !strings.HasPrefix(got.Error(), "the node is busy (4429)") {
			t.Fatalf("unexpected 4429 message: %q", got.Error())
		}
	})

	t.Run("offline 4404 preserves code and sentinel", func(t *testing.T) {
		raw := &relay.CloseError{Code: wire.CodeOffline}
		got := explain(raw)
		if relay.CodeOf(got) != wire.CodeOffline || RelayCloseCode(got) != CloseCodeOffline {
			t.Fatalf("code mismatch: relay=%d exported=%d", relay.CodeOf(got), RelayCloseCode(got))
		}
		if !errors.Is(got, ErrNodeOffline) {
			t.Fatalf("explain(4404) does not match ErrNodeOffline: %v", got)
		}
		if got.Error() != "the node is offline (4404)" {
			t.Fatalf("unexpected 4404 message: %q", got.Error())
		}
	})

	t.Run("dial returning 4430 from relay propagates structured error", func(t *testing.T) {
		ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
		defer cancel()
		rs := relaytest.New()
		defer rs.Close()
		nodeIdent, err := ident.Generate(rand.Reader)
		if err != nil {
			t.Fatal(err)
		}
		up := relay.NewUplink(rs.URL, nodeIdent)
		go up.Run(ctx)
		if err := rs.WaitOnline(ctx, nodeIdent.NodeID()); err != nil {
			t.Fatal(err)
		}
		go func() {
			conn, err := up.Accept(ctx)
			if err != nil {
				return
			}
			_ = conn.Close(wire.CodeOverCap)
		}()
		node, err := NewNode(nodeIdent.NodeID(), ident.B64.EncodeToString(nodeIdent.NoisePub), rs.URL)
		if err != nil {
			t.Fatal(err)
		}
		phone, err := NewIdentity()
		if err != nil {
			t.Fatal(err)
		}
		_, err = Dial(phone, node, "goat2", 5000)
		if err == nil {
			t.Fatal("expected Dial to fail with 4430")
		}
		if RelayCloseCode(err) != 4430 || relay.CodeOf(err) != wire.CodeOverCap || !errors.Is(err, ErrRelayOverCap) || !IsOverCap(err) {
			t.Fatalf("Dial 4430 error = %v (code=%d), want structured 4430 OverCapError/ErrRelayOverCap", err, RelayCloseCode(err))
		}
	})
}
