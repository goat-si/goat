package relayserver

import (
	"reflect"
	"strconv"
	"testing"
	"time"
)

// N-2: silent dismiss (badge sync) and APNs interruption levels.

func dismissTestMessage() PushMessage {
	badge := 0
	return PushMessage{
		Kind:          PushKindDismiss,
		EventID:       "evt-dismiss",
		Badge:         &badge,
		TTL:           time.Hour,
		ThreadID:      "thread-1",
		EnvironmentID: "node-1",
	}
}

func TestAPNsDismissIsABadgeOnlyLowPriorityPushThatExpiresAtOnce(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	if out, err := fx.send(t, PushEnvProduction, dismissTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v; want delivered", out, err)
	}
	r := fx.requests()[0]
	want := map[string]string{
		"apns-push-type":   "alert",
		"apns-priority":    "5",
		"apns-expiration":  "0",
		"apns-collapse-id": "goat-badge",
	}
	for k, v := range want {
		if got := r.header.Get(k); got != v {
			t.Errorf("header %s = %q, want %q", k, got, v)
		}
	}
	wantBody := map[string]any{
		"aps":           map[string]any{"badge": float64(0)},
		"v":             float64(1),
		"kind":          PushKindDismiss,
		"eventId":       "evt-dismiss",
		"threadId":      "thread-1",
		"environmentId": "node-1",
	}
	if got := pushDecodeJSON(t, r.body); !reflect.DeepEqual(got, wantBody) {
		t.Errorf("body = %v\nwant %v", got, wantBody)
	}
}

func TestAPNsAlertInterruptionLevels(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	for _, kind := range []string{PushKindNeedsYou, PushKindBotReply, PushKindTurnFailed} {
		m := pushTestMessage()
		m.Kind = kind
		if out, err := fx.send(t, PushEnvProduction, m); out != PushDelivered || err != nil {
			t.Fatalf("Send %s = %v, %v", kind, out, err)
		}
	}
	want := []string{"time-sensitive", "active", "active"}
	for i, r := range fx.requests() {
		aps := pushDecodeJSON(t, r.body)["aps"].(map[string]any)
		if aps["interruption-level"] != want[i] {
			t.Errorf("request %d interruption-level = %v, want %s", i, aps["interruption-level"], want[i])
		}
		if r.header.Get("apns-priority") != "10" {
			t.Errorf("request %d priority = %q, want 10", i, r.header.Get("apns-priority"))
		}
		if exp := r.header.Get("apns-expiration"); exp == "0" || exp == strconv.Itoa(0) {
			t.Errorf("request %d alerts keep their TTL expiration, got %q", i, exp)
		}
	}
}

func TestFCMDismissIsDataOnly(t *testing.T) {
	fx := newFCMFixture(t, nil)
	if out, err := fx.send(dismissTestMessage()); out != PushDelivered || err != nil {
		t.Fatalf("Send = %v, %v; want delivered", out, err)
	}
	_, sends := fx.counts()
	want := map[string]any{"message": map[string]any{
		"token": fcmTestToken,
		"data": map[string]any{
			"v": "1", "kind": PushKindDismiss, "eventId": "evt-dismiss",
			"threadId": "thread-1", "environmentId": "node-1", "badge": "0",
		},
		"android": map[string]any{
			"priority":     "NORMAL",
			"ttl":          "3600s",
			"collapse_key": "goat-dismiss:thread-1",
		},
	}}
	if got := pushDecodeJSON(t, sends[0].body); !reflect.DeepEqual(got, want) {
		t.Errorf("body = %v\nwant %v", got, want)
	}
}

func TestDismissMessageHasNoCopyAndNeedsAThread(t *testing.T) {
	p := &PushService{}
	m := p.message(pushNotify{kind: PushKindDismiss, eventID: "e", ttl: time.Hour, threadID: "thread-1"})
	if m.Title != "" || m.Body != "" || m.CollapseID != "" {
		t.Fatalf("dismiss carries alert copy: %+v", m)
	}
	if err := pushValidateMessage(m); err != nil {
		t.Fatalf("valid dismiss refused: %v", err)
	}
	m.ThreadID = ""
	if err := pushValidateMessage(m); err == nil {
		t.Fatal("dismiss without a thread accepted")
	}
}
