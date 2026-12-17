package phoneoracle

import (
	"bytes"
	"context"
	"errors"
	"net"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

func startResponder(t *testing.T, configure func(*Responder)) Node {
	t.Helper()
	id, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	r := NewResponder(id)
	if configure != nil {
		configure(r)
	}
	addr, err := r.Start()
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = r.Close() })
	return Node{ID: id.NodeID(), NoisePub: id.NoisePub, Relays: []string{"http://" + addr}}
}

func newPhone(t *testing.T) *ident.Identity {
	t.Helper()
	id, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	return id
}

// innerWS opens the inner WebSocket a phone runs over a service session's stream.
func innerWS(t *testing.T, ctx context.Context, sec *session.Secure) *websocket.Conn {
	t.Helper()
	conn := StreamConn(ctx, sec)
	client := &http.Client{Transport: &http.Transport{
		DialContext: func(context.Context, string, string) (net.Conn, error) { return conn, nil },
	}}
	ws, _, err := websocket.Dial(ctx, "ws://pen/", &websocket.DialOptions{HTTPClient: client})
	if err != nil {
		t.Fatalf("inner websocket: %v", err)
	}
	t.Cleanup(func() { _ = ws.CloseNow() })
	return ws
}

func exchange(t *testing.T, ctx context.Context, ws *websocket.Conn, send string, wantType websocket.MessageType, want string) {
	t.Helper()
	if err := ws.Write(ctx, websocket.MessageText, []byte(send)); err != nil {
		t.Fatalf("write %q: %v", send, err)
	}
	mt, got, err := ws.Read(ctx)
	if err != nil || mt != wantType || string(got) != want {
		t.Fatalf("after %q read %v %q (%v), want %v %q", send, mt, got, err, wantType, want)
	}
}

// The reference phone and the reference responder carry one session end to end over a relay URL and over a direct
// candidate: the inner WebSocket echoes, answers SEND_Z1 with a binary Z1 frame and closes cleanly on CLOSE_CLEAN.
func TestTheReferencePhoneTalksToTheReferenceResponderOverBothPaths(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	viaRelay := startResponder(t, nil)
	viaDirect := Node{ID: viaRelay.ID, NoisePub: viaRelay.NoisePub,
		Direct: []string{"ws://" + strings.TrimPrefix(viaRelay.Relays[0], "http://")}}
	for _, c := range []struct {
		name     string
		node     Node
		wantPath string
	}{{"relay", viaRelay, viaRelay.Relays[0]}, {"direct", viaDirect, "direct"}} {
		t.Run(c.name, func(t *testing.T) {
			sec, path, err := Dial(ctx, newPhone(t), c.node, "echo")
			if err != nil {
				t.Fatal(err)
			}
			if path != c.wantPath {
				t.Fatalf("path %q, want %q", path, c.wantPath)
			}
			ws := innerWS(t, ctx, sec)
			exchange(t, ctx, ws, "hello", websocket.MessageText, "hello")
			exchange(t, ctx, ws, "SEND_Z1:abc", websocket.MessageBinary, "Z1abc")
			if err := ws.Write(ctx, websocket.MessageText, []byte("CLOSE_CLEAN")); err != nil {
				t.Fatal(err)
			}
			if _, _, err := ws.Read(ctx); websocket.CloseStatus(err) != websocket.StatusNormalClosure {
				t.Fatalf("after CLOSE_CLEAN: %v, want a normal close", err)
			}
		})
	}
}

// The responder refuses by service name as the Rust interop tests expect: explained (contract v1.8 / v1.15) for
// unlisted, unregistered and policy_block, a plain 4401 for refuse-plain.
func TestTheReferenceResponderExplainsItsRefusals(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	node := startResponder(t, nil)
	for name, reason := range map[string]string{
		"refuse-unlisted":     session.RefusedUnlisted,
		"refuse-unregistered": session.RefusedUnregistered,
		"refuse-unknown":      "policy_block",
		"refuse-plain":        "",
	} {
		_, _, err := Dial(ctx, newPhone(t), node, name)
		if relay.CodeOf(err) != wire.CodeNotAdmitted {
			t.Fatalf("%s: %v, want close %d", name, err, wire.CodeNotAdmitted)
		}
		var refused *session.RefusedError
		if got := errors.As(err, &refused); got != (reason != "") || got && refused.Reason != reason {
			t.Fatalf("%s: %v, want reason %q", name, err, reason)
		}
	}
}

// A session on the direct-address stream answers the responder's own listener address.
func TestTheReferenceResponderAnswersItsDirectAddress(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	node := startResponder(t, nil)
	sec, _, err := OpenSecure(ctx, newPhone(t), node, session.KindSession, nil,
		session.Payload{V: 1, Stream: directaddrs.Stream, Name: "goat2", Refusal: 1})
	if err != nil {
		t.Fatal(err)
	}
	defer sec.Close(wire.CodeNormal)
	rec, err := sec.Recv(ctx)
	if err != nil {
		t.Fatal(err)
	}
	addrs, err := directaddrs.Decode(rec)
	if want := strings.TrimPrefix(node.Relays[0], "http://"); err != nil || len(addrs) != 1 || addrs[0] != want {
		t.Fatalf("addresses %v (%v), want [%s]", addrs, err, want)
	}
}

// Pair joins with the invite's secret only: the session carries the echo and a 6-digit code, a wrong secret or a
// responder without the invite is refused.
func TestPairJoinsOnlyWithTheInvitesSecret(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	secret := bytes.Repeat([]byte{7}, 32)
	node := startResponder(t, func(r *Responder) { r.InviteSecret = secret })
	p, err := Pair(ctx, newPhone(t), node, "goat2", secret)
	if err != nil {
		t.Fatal(err)
	}
	if len(p.Code) != 6 || len(p.SAS) == 0 || p.Path != node.Relays[0] {
		t.Fatalf("pairing %+v", p)
	}
	exchange(t, ctx, innerWS(t, ctx, p.Secure), "paired", websocket.MessageText, "paired")

	if _, err := Pair(ctx, newPhone(t), node, "goat2", bytes.Repeat([]byte{8}, 32)); err == nil {
		t.Fatal("a wrong invite secret paired")
	}
	if _, err := Pair(ctx, newPhone(t), startResponder(t, nil), "goat2", secret); err == nil {
		t.Fatal("a responder without the invite paired")
	}
	if _, err := Pair(ctx, newPhone(t), node, "goat2", secret[:31]); err == nil {
		t.Fatal("a short invite secret was accepted")
	}
}

// The admission exchange returns the queued request only when the node's code is this session's pairing code.
func TestAccountPhoneAdmitChecksTheNodesCode(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	node := startResponder(t, func(r *Responder) { r.AccountPhone = true })
	reply, err := RequestAccountPhoneAdmit(ctx, newPhone(t), node, ` {"a":{"sub":"s"}} `, "Jun's iPhone", "iOS")
	if err != nil {
		t.Fatal(err)
	}
	if reply.RequestID != "req-oracle" || len(reply.Code) != 6 || reply.NodeID != node.ID ||
		reply.NoisePub != ident.B64.EncodeToString(node.NoisePub) {
		t.Fatalf("reply %+v", reply)
	}
	if _, err := RequestAccountPhoneAdmit(ctx, newPhone(t), node, `{}`, "bad-code", "ios"); err == nil ||
		!strings.Contains(err.Error(), "SAS mismatch") {
		t.Fatalf("a wrong code: %v, want a SAS mismatch", err)
	}
	if _, err := RequestAccountPhoneAdmit(ctx, newPhone(t), node, "not json", "x", "ios"); err == nil ||
		!strings.Contains(err.Error(), "valid login assertion JSON") {
		t.Fatalf("an invalid assertion: %v", err)
	}
	if _, err := RequestAccountPhoneAdmit(ctx, newPhone(t), startResponder(t, nil), `{}`, "x", "ios"); err == nil {
		t.Fatal("a responder without account admission answered")
	}
}

func TestAdmitInputsAreNormalizedAsThePhoneSendsThem(t *testing.T) {
	if got := AdmitLabel("  "); got != "Phone" {
		t.Fatalf("empty label %q", got)
	}
	if got := AdmitLabel(strings.Repeat("x", 70)); len(got) != 64 {
		t.Fatalf("label kept %d bytes", len(got))
	}
	for in, want := range map[string]string{" IOS ": "ios", "android": "android", "web": "mobile", "": "mobile"} {
		if got := AdmitPlatform(in); got != want {
			t.Fatalf("platform %q -> %q, want %q", in, got, want)
		}
	}
	for in, want := range map[string]string{"Jun's iPhone": "juns-iphone", "a b_c.d": "a-b-c-d", "  ": "mobile-phone", "---": "mobile-phone"} {
		if got := LoginDeviceName(in); got != want {
			t.Fatalf("login name %q -> %q, want %q", in, got, want)
		}
	}
}
