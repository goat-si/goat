package relayserver_test

import (
	"bytes"
	"crypto/ed25519"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"net/http"
	"os"
	"slices"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

const sealCollapse = "0123456789abcdef0123456789abcdef"

func envelope(device string, seq int64, op string) relayserver.PushSealedEnvelope {
	return relayserver.PushSealedEnvelope{DeviceID: device, V: 1, Kid: "AAECAwQFBgcICQoLDA0ODw", Ep: 1, Seq: seq, Op: op,
		CollapseToken: sealCollapse, Ct: strings.Repeat("A", 200)}
}

func sealedReq(event string, envelopes ...relayserver.PushSealedEnvelope) relayserver.PushNotifyRequest {
	if envelopes == nil {
		envelopes = []relayserver.PushSealedEnvelope{}
	}
	ttl := 3600
	return relayserver.PushNotifyRequest{AccountID: acct, EventID: event, TTLSec: &ttl, SealedEnvelopes: &envelopes, TsMs: now()}
}

func signSealed(host *ident.Identity, q relayserver.PushNotifyRequest) []byte {
	ttl := 0
	if q.TTLSec != nil {
		ttl = *q.TTLSec
	}
	var envelopes []relayserver.PushSealedEnvelope
	if q.SealedEnvelopes != nil {
		envelopes = *q.SealedEnvelopes
	}
	msg := relayserver.PushNotifyMessageV3(q.AccountID, q.EventID, ttl, q.BadgeHint, q.TsMs, q.WithheldDeviceIDs, envelopes)
	q.PubKey = ident.B64.EncodeToString(host.SignPub)
	q.Signature = ident.B64.EncodeToString(ed25519.Sign(host.SignPriv, msg))
	b, _ := json.Marshal(q)
	return b
}

func TestPushSealedMessageMatchesTheSharedVector(t *testing.T) {
	raw, err := os.ReadFile("../../../crates/goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json")
	if err != nil {
		t.Fatal(err)
	}
	var f struct {
		Notify struct {
			relayserver.PushNotifyRequest
			MessageHex      string
			EmptyMessageHex string
		}
	}
	if err := json.Unmarshal(raw, &f); err != nil {
		t.Fatal(err)
	}
	n := f.Notify
	if n.SealedEnvelopes == nil || len(*n.SealedEnvelopes) == 0 || len(n.WithheldDeviceIDs) == 0 || n.BadgeHint == nil {
		t.Fatal("the vector has no envelopes, withheld ids or badge")
	}
	got := relayserver.PushNotifyMessageV3(n.AccountID, n.EventID, *n.TTLSec, n.BadgeHint, n.TsMs, n.WithheldDeviceIDs, *n.SealedEnvelopes)
	if hex.EncodeToString(got) != n.MessageHex {
		t.Errorf("message = %x\nwant %s", got, n.MessageHex)
	}
	got = relayserver.PushNotifyMessageV3(n.AccountID, n.EventID, *n.TTLSec, nil, n.TsMs, nil, nil)
	if hex.EncodeToString(got) != n.EmptyMessageHex {
		t.Errorf("empty message = %x\nwant %s", got, n.EmptyMessageHex)
	}
}

func TestPushSealedGoesToItsDeviceAndNamesTheOthers(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	phone, two, old, host := newIdent(t), newIdent(t), newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "ios-1", relayserver.PushPlatformIOS, iosToken)
	// One Android phone registered under two ids, as it does for two computers.
	registerDevice(t, e, two, "and-a", relayserver.PushPlatformAndroid, "fcm-1")
	registerDevice(t, e, two, "and-b", relayserver.PushPlatformAndroid, "fcm-1")
	registerDevice(t, e, old, "old", relayserver.PushPlatformAndroid, "fcm-2")
	ent := e.ent(acct, host.NodeID(), "push:notify")
	expect := func(body []byte, want string) {
		t.Helper()
		if code, got := e.notifyRaw(body, ent); code != http.StatusAccepted || strings.TrimSpace(got) != want {
			t.Fatalf("notify: %d %s\nwant %s", code, got, want)
		}
	}
	q := sealedReq("ev-1", envelope("ios-1", 1, "alert"), envelope("and-a", 9, "alert"), envelope("unknown", 1, "alert"))
	expect(signSealed(host, q), `{"accepted":2,"coalesced":0,"duplicate":0,"rateLimited":0,"unavailable":0,"unsealedDeviceIds":["old"],"goneDeviceIds":["unknown"]}`)
	ios, android := e.ios.next(t), e.android.next(t)
	if ios.msg.Sealed == nil || ios.msg.Sealed.DeviceID != "ios-1" || android.msg.Sealed == nil || android.msg.Sealed.Seq != 9 {
		t.Fatalf("envelopes went to the wrong devices: %+v %+v", ios.msg.Sealed, android.msg.Sealed)
	}
	for _, m := range []relayserver.PushMessage{ios.msg, android.msg} {
		if m.Kind != "" || m.Title != "" || m.ThreadID != "" || m.Badge != nil || m.CollapseID != sealCollapse {
			t.Errorf("sealed message carries more than its envelope: %+v", m)
		}
	}
	e.android.none(t)
	// The same event again is a duplicate.
	expect(signSealed(host, q), `{"accepted":0,"coalesced":0,"duplicate":2,"rateLimited":0,"unavailable":0,"unsealedDeviceIds":["old"],"goneDeviceIds":["unknown"]}`)
	// Without envelopes nothing is sent; a withheld id hides every registration with its token.
	q = sealedReq("ev-2")
	q.WithheldDeviceIDs = []string{"and-b", "never-seen"}
	expect(signSealed(host, q), `{"accepted":0,"coalesced":0,"duplicate":0,"rateLimited":0,"unavailable":0,"unsealedDeviceIds":["ios-1","old"]}`)
	e.ios.none(t)
	e.android.none(t)
}

func TestPushSealedRefusesReadableFieldsAndBadEnvelopes(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	phone, host := newIdent(t), newIdent(t)
	registerDevice(t, e, phone, "ios-1", relayserver.PushPlatformIOS, iosToken)
	ent := e.ent(acct, host.NodeID(), "push:notify")
	good := func() relayserver.PushNotifyRequest { return sealedReq("ev-1", envelope("ios-1", 1, "alert")) }
	num := func(n int) *int { return &n }
	first := func(mut func(*relayserver.PushSealedEnvelope)) func(*relayserver.PushNotifyRequest) {
		return func(q *relayserver.PushNotifyRequest) { mut(&(*q.SealedEnvelopes)[0]) }
	}
	type env = relayserver.PushSealedEnvelope
	for name, mut := range map[string]func(*relayserver.PushNotifyRequest){
		"kind":        func(q *relayserver.PushNotifyRequest) { q.Kind = "needs_you" },
		"thread":      func(q *relayserver.PushNotifyRequest) { q.ThreadID = "thr_1" },
		"bot":         func(q *relayserver.PushNotifyRequest) { q.BotID = "main" },
		"environment": func(q *relayserver.PushNotifyRequest) { q.EnvironmentID = "node" },
		"targets":     func(q *relayserver.PushNotifyRequest) { q.TargetDeviceIDs = []string{"ios-1"} },
		"alert badge": func(q *relayserver.PushNotifyRequest) { q.BadgeHint = num(1) },
		"no ttl":      func(q *relayserver.PushNotifyRequest) { q.TTLSec = nil },
		"ttl 0":       func(q *relayserver.PushNotifyRequest) { q.TTLSec = num(0) },
		"ttl long":    func(q *relayserver.PushNotifyRequest) { q.TTLSec = num(3601) },
		"no envelopes": func(q *relayserver.PushNotifyRequest) {
			q.SealedEnvelopes, q.WithheldDeviceIDs = nil, []string{"x"}
		},
		"withheld id":    func(q *relayserver.PushNotifyRequest) { q.WithheldDeviceIDs = []string{"a/b"} },
		"withheld count": func(q *relayserver.PushNotifyRequest) { q.WithheldDeviceIDs = slices.Repeat([]string{"a"}, 65) },
		"twice": func(q *relayserver.PushNotifyRequest) {
			*q.SealedEnvelopes = append(*q.SealedEnvelopes, envelope("ios-1", 2, "alert"))
		},
		"too many": func(q *relayserver.PushNotifyRequest) {
			*q.SealedEnvelopes = nil
			for i := range 17 {
				*q.SealedEnvelopes = append(*q.SealedEnvelopes, envelope(fmt.Sprintf("d%d", i), 1, "alert"))
			}
		},
		"version":   first(func(e *env) { e.V = 2 }),
		"kid":       first(func(e *env) { e.Kid = "thread one" }),
		"epoch":     first(func(e *env) { e.Ep = 0 }),
		"seq 0":     first(func(e *env) { e.Seq = 0 }),
		"seq large": first(func(e *env) { e.Seq = 1 << 53 }),
		"op":        first(func(e *env) { e.Op = "needs_you" }),
		"collapse":  first(func(e *env) { e.CollapseToken = "goat-turn:thr_1" }),
		"ct text":   first(func(e *env) { e.Ct = "Deploy build 42 to production?" }),
		"ct long":   first(func(e *env) { e.Ct = strings.Repeat("A", 2753) }),
		"ct short":  first(func(e *env) { e.Ct = strings.Repeat("A", 22) }),
	} {
		q := good()
		mut(&q)
		if code, body := e.notifyRaw(signSealed(host, q), ent); code != http.StatusBadRequest {
			t.Errorf("%s: %d %s, want 400", name, code, body)
		}
	}
	// Members an envelope does not have, or lacks.
	raw := signSealed(host, good())
	for _, c := range [][2]string{{`"v":1,`, `"v":1,"title":"x",`}, {`"v":1,`, ""}, {`"seq":1`, `"seq":"1"`}} {
		if code, body := e.notifyRaw(bytes.Replace(raw, []byte(c[0]), []byte(c[1]), 1), ent); code != http.StatusBadRequest {
			t.Errorf("%q: %d %s, want 400", c[1], code, body)
		}
	}
	// A changed envelope no longer matches the signature.
	if code, _ := e.notifyRaw(bytes.Replace(raw, []byte(`"seq":1`), []byte(`"seq":2`), 1), ent); code != http.StatusUnauthorized {
		t.Errorf("changed envelope: %d, want 401", code)
	}
	if code, _ := e.notifyRaw(signSealed(newIdent(t), good()), ent); code != http.StatusForbidden {
		t.Errorf("another host's key: %d, want 403", code)
	}
	e.ios.none(t)
	// A clear may carry the badge.
	q := sealedReq("ev-c", envelope("ios-1", 3, "clear"))
	q.BadgeHint = num(2)
	if code, body := e.notifyRaw(signSealed(host, q), ent); code != http.StatusAccepted {
		t.Fatalf("clear: %d %s", code, body)
	}
	if m := e.ios.next(t).msg; m.Badge == nil || *m.Badge != 2 {
		t.Errorf("clear badge = %v, want 2", m.Badge)
	}
}

func TestPushSealedSixteenOfTheLargestFitOneRequest(t *testing.T) {
	e := newPushEnv(t, relayserver.PushConfig{}, false)
	host := newIdent(t)
	q := sealedReq("ev-1")
	for i := range 16 {
		v := envelope(fmt.Sprintf("%0128d", i), 1<<53-1, "alert")
		v.Ep, v.Ct = 1<<32-1, strings.Repeat("A", 2752)
		*q.SealedEnvelopes = append(*q.SealedEnvelopes, v)
	}
	for i := range 64 {
		q.WithheldDeviceIDs = append(q.WithheldDeviceIDs, fmt.Sprintf("w%0127d", i))
	}
	if code, body := e.notifyRaw(signSealed(host, q), e.ent(acct, host.NodeID(), "push:notify")); code != http.StatusAccepted {
		t.Fatalf("notify: %d %s", code, body)
	}
}
