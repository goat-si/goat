package relayserver_test

import (
	"crypto/ed25519"
	"encoding/json"
	"net/http"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

func TestPushNotifyDismissNeedsThreadAndReachesDevices(t *testing.T) {
	env := newPushEnv(t, relayserver.PushConfig{CoalesceWindow: 1}, false)
	phone := newIdent(t)
	host := newIdent(t)
	now := time.Now().UnixMilli()
	reg, _ := json.Marshal(signedReg(phone, "acct-1", "dev-ios", relayserver.PushPlatformIOS, "aabbccdd", relayserver.PushEnvSandbox, now))
	if code, msg := env.putRaw("dev-ios", reg, env.ent("acct-1", phone.NodeID(), "push:register")); code != http.StatusOK {
		t.Fatalf("register failed: %d %s", code, msg)
	}
	hostEnt := env.ent("acct-1", host.NodeID(), "push:notify")
	post := func(eventID, threadID string) (int, string) {
		badge := 0
		var msg []byte
		if threadID != "" {
			msg = relayserver.PushNotifyMessageV2("acct-1", eventID, relayserver.PushKindDismiss, nil, nil, &badge, now, threadID, "", host.NodeID())
		} else {
			msg = relayserver.PushNotifyMessage("acct-1", eventID, relayserver.PushKindDismiss, nil, nil, &badge, now)
		}
		q := relayserver.PushNotifyRequest{
			AccountID: "acct-1", EventID: eventID, Kind: relayserver.PushKindDismiss, BadgeHint: &badge,
			ThreadID: threadID, TsMs: now, PubKey: ident.B64.EncodeToString(host.SignPub),
			Signature: ident.B64.EncodeToString(ed25519.Sign(host.SignPriv, msg)),
		}
		if threadID != "" {
			q.EnvironmentID = host.NodeID()
		}
		body, _ := json.Marshal(q)
		return env.do(http.MethodPost, "/v1/push/notify", body, map[string]string{
			"Content-Type": "application/json", "Authorization": "Bearer " + hostEnt,
		})
	}
	if code, body := post("ev-dismiss-0", ""); code != http.StatusBadRequest {
		t.Fatalf("dismiss without threadId: got %d %s, want 400", code, body)
	}
	if code, body := post("ev-dismiss-1", "thr_abc"); code != http.StatusAccepted {
		t.Fatalf("dismiss: got %d %s, want 202", code, body)
	}
	sent := env.ios.next(t)
	if sent.msg.Kind != relayserver.PushKindDismiss || sent.msg.ThreadID != "thr_abc" || sent.msg.Title != "" {
		t.Fatalf("dismiss message = %+v", sent.msg)
	}
	if sent.msg.Badge == nil || *sent.msg.Badge != 0 {
		t.Fatalf("dismiss badge = %v, want 0", sent.msg.Badge)
	}
}
