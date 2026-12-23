package relayserver

import (
	"reflect"
	"strings"
	"testing"
	"time"
)

func sealedTestMessage(op string, badge *int) PushMessage {
	const c = "0123456789abcdef0123456789abcdef"
	return PushMessage{EventID: "evt-1", TTL: time.Hour, CollapseID: c, Badge: badge, Sealed: &PushSealedEnvelope{
		DeviceID: "dev-1", V: 1, Kid: "AAECAwQFBgcICQoLDA0ODw", Ep: 1, Seq: 42, Op: op, CollapseToken: c, Ct: strings.Repeat("A", 2752)}}
}

func TestAPNsSealedAlertIsNeutralAndClearIsSilent(t *testing.T) {
	fx := newAPNsFixture(t, nil)
	badge := 2
	for _, m := range []PushMessage{sealedTestMessage("alert", nil), sealedTestMessage("clear", &badge)} {
		if out, err := fx.send(t, PushEnvProduction, m); out != PushDelivered || err != nil {
			t.Fatalf("Send = %v, %v", out, err)
		}
	}
	for i, want := range []struct {
		op, priority string
		aps          map[string]any
	}{
		{"alert", "10", map[string]any{"alert": map[string]any{"title": "GOAT", "body": "New notification"}, "mutable-content": float64(1), "sound": "default"}},
		{"clear", "5", map[string]any{"badge": float64(2), "content-available": float64(1)}},
	} {
		r := fx.requests()[i]
		if got := r.header.Get("apns-push-type"); got != "alert" {
			t.Errorf("%s: push type %q", want.op, got)
		}
		if got := r.header.Get("apns-priority"); got != want.priority {
			t.Errorf("%s: priority %q, want %s", want.op, got, want.priority)
		}
		if got := r.header.Get("apns-collapse-id"); got != "0123456789abcdef0123456789abcdef" {
			t.Errorf("%s: collapse id %q", want.op, got)
		}
		body := map[string]any{"aps": want.aps, "goat_seal": map[string]any{"v": float64(1), "kid": "AAECAwQFBgcICQoLDA0ODw", "ep": float64(1),
			"seq": float64(42), "op": want.op, "c": "0123456789abcdef0123456789abcdef", "ct": strings.Repeat("A", 2752)}}
		if got := pushDecodeJSON(t, r.body); !reflect.DeepEqual(got, body) {
			t.Errorf("%s: body = %v\nwant %v", want.op, got, body)
		}
		if len(r.body) > 4096 {
			t.Errorf("%s: %d bytes, over the APNs limit", want.op, len(r.body))
		}
	}
}

func TestFCMSealedIsDataOnly(t *testing.T) {
	fx := newFCMFixture(t, nil)
	badge := 2
	for i, c := range []struct {
		op, priority string
		badge        *int
	}{{"alert", "HIGH", nil}, {"clear", "NORMAL", &badge}} {
		if out, err := fx.send(sealedTestMessage(c.op, c.badge)); out != PushDelivered || err != nil {
			t.Fatalf("Send = %v, %v", out, err)
		}
		_, sends := fx.counts()
		want := map[string]any{"message": map[string]any{
			"token": fcmTestToken,
			"data": map[string]any{"goat_seal_v": "1", "goat_seal_kid": "AAECAwQFBgcICQoLDA0ODw", "goat_seal_ep": "1", "goat_seal_seq": "42",
				"goat_seal_op": c.op, "goat_seal_c": "0123456789abcdef0123456789abcdef", "goat_seal_ct": strings.Repeat("A", 2752)},
			"android": map[string]any{"priority": c.priority, "ttl": "3600s", "collapse_key": "0123456789abcdef0123456789abcdef"},
		}}
		if got := pushDecodeJSON(t, sends[i].body); !reflect.DeepEqual(got, want) {
			t.Errorf("%s: body = %v\nwant %v", c.op, got, want)
		}
	}
}
