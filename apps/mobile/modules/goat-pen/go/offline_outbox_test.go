package penbridge

import (
	"bytes"
	"encoding/hex"
	"encoding/json"
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/mobile"
)

const (
	bridgeT0   int64 = 1800000000000
	bridgeHour int64 = 3600000
	// Same fixtures as pen/mobile/offline_outbox_test.go: the phone's P-256 scalar, the host's
	// Ed25519 key (seed [9; 32]) and the host's grant of uplink key epoch 1 for "phone-a" on "host-1".
	bridgePhoneScalar = "066c7132fdcd49a12430a0d32ab64f397a2c6d887ceb517890471d7a54f14a58"
	bridgeHostPub     = "fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f618"
)

var bridgeHostGrant = strings.Join([]string{
	"03020000000000000002000001a3185c5000000001a318933e8000000001000770686f6e652d610006686f73742d3100",
	"0c75706c696e6b2d6b65792d31fd1724385aa0c75b64fb78cd602fa1d991fdebf76b13c58ed702eac835e9f61804c295",
	"5bb96fe3870ab7e6683da040cc71e5402a9091b90fa320495cc19673570f3a793e64ed4560d88778fb9860633ca18d04",
	"cf7e1fde28ca99643c95c404049cefe7a1f861e4195100b680779cccfae0d99726af0013f60bba728e8fd0a764469717",
	"b5dbf8271610db055419741a134f9dfc26f5493e7d7d5d6a69120f5cac5c69024c35571f8cbeb7f27336d13dee21be05",
	"30a1f7f8a34d53ac1073654e512b96a7e07da234839f8b1fcf9b1b51886c13bf700042672a63d41c341ddff69d0c",
}, "")

func bridgeUnhex(t *testing.T, s string) []byte {
	t.Helper()
	b, err := hex.DecodeString(s)
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func TestOfflineOutboxBridgeFlowAndCodes(t *testing.T) {
	id, err := mobile.NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	box, err := CreateOfflineOutbox("phone-a", "host-1", bridgeUnhex(t, bridgePhoneScalar), id, bridgeUnhex(t, bridgeHostPub), 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := box.EnqueueApproval("req-1", []byte("ok"), bridgeHour, bridgeT0); OfflineErrorCode(err) != OfflineNoUplinkKeyCode {
		t.Fatalf("before a grant: %v", err)
	}
	opened, err := box.OpenDownlinkJSON(b64URL.EncodeToString(bridgeUnhex(t, bridgeHostGrant)), bridgeT0+1)
	if err != nil || opened != `{"kind":2,"requestId":"uplink-key-1","sequence":2}` {
		t.Fatalf("grant: %s %v", opened, err)
	}
	if _, err := box.OpenDownlinkJSON(b64URL.EncodeToString(bridgeUnhex(t, bridgeHostGrant)), bridgeT0+2); OfflineErrorCode(err) != OfflineReplayCode ||
		!strings.HasPrefix(err.Error(), OfflineReplayCode+": ") {
		t.Fatalf("replayed grant: %v", err)
	}
	if _, err := box.EnqueueApproval("req-1", []byte("accept"), bridgeHour, bridgeT0+3); err != nil {
		t.Fatal(err)
	}
	if _, err := box.EnqueueApproval("req-1", []byte("deny"), bridgeHour, bridgeT0+3); OfflineErrorCode(err) != OfflineAlreadyAnsweredCode {
		t.Fatalf("second answer: %v", err)
	}
	raw, err := box.LeaseJSON(10, 30000, bridgeT0+4)
	if err != nil {
		t.Fatal(err)
	}
	var lease offlineLeaseJSON
	if err := json.Unmarshal([]byte(raw), &lease); err != nil || len(lease.Items) != 1 || lease.Items[0].RequestID != "req-1" || lease.Items[0].Envelope == "" {
		t.Fatalf("lease %s: %v", raw, err)
	}

	dek := bytes.Repeat([]byte{5}, 32)
	sealed, err := box.ExportSealedState(dek)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := RestoreOfflineOutbox(sealed, nil, id); OfflineErrorCode(err) != SealedKeyLostCode {
		t.Fatalf("lost key: %v", err)
	}
	back, err := RestoreOfflineOutbox(sealed, dek, id)
	if err != nil || back.PendingCount() != 1 {
		t.Fatalf("restore: %v", err)
	}
	if n, err := box.Ack(lease.Token, "1", bridgeT0+5); err != nil || n != 1 {
		t.Fatalf("ack: %d %v", n, err)
	}

	tomb := box.Revoke("ws-4401", bridgeT0+6)
	if !strings.Contains(tomb, `"reason":"ws-4401"`) || box.RecipientPublicKeyBase64() != "" {
		t.Fatalf("tombstone %s", tomb)
	}
	if _, err := box.LeaseJSON(1, 1, bridgeT0+7); OfflineErrorCode(err) != OfflineRevokedCode {
		t.Fatalf("after revoke: %v", err)
	}
}
