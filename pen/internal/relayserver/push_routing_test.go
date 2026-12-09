package relayserver_test

import (
	"bytes"
	"crypto/ed25519"
	"encoding/json"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

func TestPushNotifyMessageV2VectorMatchesRust(t *testing.T) {
	badge := 2
	got := relayserver.PushNotifyMessageV2("a", "e", "bot_reply", nil, nil, &badge, 12, "thr_1", "main", "node1")
	want := []byte("pen-push/2 notify\x00a\x00e\x00bot_reply\x00\x00\x002\x0012\x00thr_1\x00main\x00node1")
	if !bytes.Equal(got, want) {
		t.Fatalf("vector mismatch:\ngot  %q\nwant %q", got, want)
	}
}

func TestPushNotifyRoutingAndAntiSpoofing(t *testing.T) {
	env := newPushEnv(t, relayserver.PushConfig{CoalesceWindow: 1}, false)
	phone := newIdent(t)
	host := newIdent(t)
	now := time.Now().UnixMilli()

	// Register one iOS and one Android device.
	iosReg, _ := json.Marshal(signedReg(phone, "acct-1", "dev-ios", relayserver.PushPlatformIOS, "aabbccdd", relayserver.PushEnvSandbox, now))
	if code, msg := env.putRaw("dev-ios", iosReg, env.ent("acct-1", phone.NodeID(), "push:register")); code != http.StatusOK {
		t.Fatalf("ios register failed: %d %s", code, msg)
	}
	phone2 := newIdent(t)
	andReg, _ := json.Marshal(signedReg(phone2, "acct-1", "dev-and", relayserver.PushPlatformAndroid, "fcm-tok-1", relayserver.PushEnvProduction, now))
	if code, msg := env.putRaw("dev-and", andReg, env.ent("acct-1", phone2.NodeID(), "push:register")); code != http.StatusOK {
		t.Fatalf("android register failed: %d %s", code, msg)
	}

	hostEnt := env.ent("acct-1", host.NodeID(), "push:notify")
	postNotify := func(q relayserver.PushNotifyRequest) (int, string) {
		body, _ := json.Marshal(q)
		return env.do(http.MethodPost, "/v1/push/notify", body, map[string]string{
			"Content-Type":  "application/json",
			"Authorization": "Bearer " + hostEnt,
		})
	}

	// 1. Valid v2 notify carries threadId, botId, environmentId and badgeHint to both platforms.
	badge := 3
	sig := ed25519.Sign(host.SignPriv, relayserver.PushNotifyMessageV2(
		"acct-1", "ev-v2-1", relayserver.PushKindBotReply, nil, nil, &badge, now,
		"thr_abc", "main", host.NodeID(),
	))
	code, body := postNotify(relayserver.PushNotifyRequest{
		AccountID:     "acct-1",
		EventID:       "ev-v2-1",
		Kind:          relayserver.PushKindBotReply,
		BadgeHint:     &badge,
		ThreadID:      "thr_abc",
		BotID:         "main",
		EnvironmentID: host.NodeID(),
		TsMs:          now,
		PubKey:        ident.B64.EncodeToString(host.SignPub),
		Signature:     ident.B64.EncodeToString(sig),
	})
	if code != http.StatusAccepted {
		t.Fatalf("expected 202, got %d: %s", code, body)
	}
	iosSent := env.ios.next(t)
	andSent := env.android.next(t)
	for name, sent := range map[string]sentPush{"ios": iosSent, "android": andSent} {
		if sent.msg.ThreadID != "thr_abc" || sent.msg.BotID != "main" || sent.msg.EnvironmentID != host.NodeID() {
			t.Fatalf("%s routing mismatch: %+v", name, sent.msg)
		}
		if sent.msg.Badge == nil || *sent.msg.Badge != 3 {
			t.Fatalf("%s badge mismatch: %v", name, sent.msg.Badge)
		}
	}

	// 2. Spoofed environmentId (different from signing host's NodeID) is rejected 403.
	other := newIdent(t)
	spoofSig := ed25519.Sign(host.SignPriv, relayserver.PushNotifyMessageV2(
		"acct-1", "ev-spoof", relayserver.PushKindNeedsYou, nil, nil, nil, now,
		"thr_abc", "", other.NodeID(),
	))
	code, _ = postNotify(relayserver.PushNotifyRequest{
		AccountID:     "acct-1",
		EventID:       "ev-spoof",
		Kind:          relayserver.PushKindNeedsYou,
		ThreadID:      "thr_abc",
		EnvironmentID: other.NodeID(),
		TsMs:          now,
		PubKey:        ident.B64.EncodeToString(host.SignPub),
		Signature:     ident.B64.EncodeToString(spoofSig),
	})
	if code != http.StatusForbidden {
		t.Fatalf("expected 403 for spoofed environmentId, got %d", code)
	}

	// 3. Invalid threadId (space / traversal) is rejected 400.
	badSig := ed25519.Sign(host.SignPriv, relayserver.PushNotifyMessageV2(
		"acct-1", "ev-bad-id", relayserver.PushKindNeedsYou, nil, nil, nil, now,
		"chat text with spaces", "", host.NodeID(),
	))
	code, _ = postNotify(relayserver.PushNotifyRequest{
		AccountID:     "acct-1",
		EventID:       "ev-bad-id",
		Kind:          relayserver.PushKindNeedsYou,
		ThreadID:      "chat text with spaces",
		EnvironmentID: host.NodeID(),
		TsMs:          now,
		PubKey:        ident.B64.EncodeToString(host.SignPub),
		Signature:     ident.B64.EncodeToString(badSig),
	})
	if code != http.StatusBadRequest {
		t.Fatalf("expected 400 for non-opaque threadId, got %d", code)
	}

	// 4. Signing a v2 payload with a v1 signature is rejected 401.
	v1Sig := ed25519.Sign(host.SignPriv, relayserver.PushNotifyMessage(
		"acct-1", "ev-downgrade", relayserver.PushKindNeedsYou, nil, nil, nil, now,
	))
	code, _ = postNotify(relayserver.PushNotifyRequest{
		AccountID:     "acct-1",
		EventID:       "ev-downgrade",
		Kind:          relayserver.PushKindNeedsYou,
		ThreadID:      "thr_abc",
		EnvironmentID: host.NodeID(),
		TsMs:          now,
		PubKey:        ident.B64.EncodeToString(host.SignPub),
		Signature:     ident.B64.EncodeToString(v1Sig),
	})
	if code != http.StatusUnauthorized {
		t.Fatalf("expected 401 when v1 sig is paired with routing fields, got %d", code)
	}

	// 5. turn_completed and turn_failed deliver distinct bodies and <= 64-byte per-thread collapse IDs,
	// even when threadId is the maximum 128 bytes.
	longThreadID := "thr_" + strings.Repeat("a", 124)
	turnSig := ed25519.Sign(host.SignPriv, relayserver.PushNotifyMessageV2(
		"acct-1", "ev-turn-1", relayserver.PushKindTurnCompleted, nil, nil, nil, now,
		longThreadID, "", host.NodeID(),
	))
	code, _ = postNotify(relayserver.PushNotifyRequest{
		AccountID:     "acct-1",
		EventID:       "ev-turn-1",
		Kind:          relayserver.PushKindTurnCompleted,
		ThreadID:      longThreadID,
		EnvironmentID: host.NodeID(),
		TsMs:          now,
		PubKey:        ident.B64.EncodeToString(host.SignPub),
		Signature:     ident.B64.EncodeToString(turnSig),
	})
	if code != http.StatusAccepted {
		t.Fatalf("turn_completed with 128-byte threadId returned %d, want 202", code)
	}
	iosTurn := env.ios.next(t)
	if iosTurn.msg.Body != "Turn finished" {
		t.Fatalf("turn_completed body = %q, want %q", iosTurn.msg.Body, "Turn finished")
	}
	if len(iosTurn.msg.CollapseID) == 0 || len(iosTurn.msg.CollapseID) > 64 || iosTurn.msg.CollapseID == "goat-bot-reply" {
		t.Fatalf("unexpected turn_completed collapseID: %q", iosTurn.msg.CollapseID)
	}

	failSig := ed25519.Sign(host.SignPriv, relayserver.PushNotifyMessageV2(
		"acct-1", "ev-turn-2", relayserver.PushKindTurnFailed, nil, nil, nil, now,
		"thr_short", "", host.NodeID(),
	))
	code, _ = postNotify(relayserver.PushNotifyRequest{
		AccountID:     "acct-1",
		EventID:       "ev-turn-2",
		Kind:          relayserver.PushKindTurnFailed,
		ThreadID:      "thr_short",
		EnvironmentID: host.NodeID(),
		TsMs:          now,
		PubKey:        ident.B64.EncodeToString(host.SignPub),
		Signature:     ident.B64.EncodeToString(failSig),
	})
	if code != http.StatusAccepted {
		t.Fatalf("turn_failed returned %d, want 202", code)
	}
	iosFail := env.ios.next(t)
	if iosFail.msg.Body != "Turn failed" || iosFail.msg.CollapseID != "goat-turn:thr_short" {
		t.Fatalf("turn_failed got body=%q collapse=%q", iosFail.msg.Body, iosFail.msg.CollapseID)
	}
}
