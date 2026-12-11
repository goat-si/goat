package login

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

func TestVouchMessageVector(t *testing.T) {
	seed := make([]byte, 32)
	for i := range seed {
		seed[i] = byte(i + 1)
	}
	priv := ed25519.NewKeyFromSeed(seed)
	mesh := ident.NodeID(priv.Public().(ed25519.PublicKey))
	msg := VouchMessage("acct_vector", mesh, bytes.Repeat([]byte{0x11}, 32), bytes.Repeat([]byte{0x22}, 32), 1765400000000)
	const wantMessage = "70656e2d6c6f67696e2f31206d6573682d766f756368616363745f766563746f72006d7733616d3436773577656578346134667172633361766e756100111111111111111111111111111111111111111111111111111111111111111122222222222222222222222222222222222222222222222222222222222222220000019b0a0a3600"
	const wantSig = "lv3hoz2ycucw4DpyrOUES9IHMs2gTY5Ls0lEsgUaqRXwU_fYtSnI2TMKzuhmrv3XHtwgLDL9QmclbZEe6_jXCQ"
	if got := hex.EncodeToString(msg); got != wantMessage {
		t.Fatalf("message = %s", got)
	}
	if got := ident.B64.EncodeToString(ed25519.Sign(priv, msg)); got != wantSig {
		t.Fatalf("signature = %s", got)
	}
}

func TestVouchClientProofAndErrors(t *testing.T) {
	seed := bytes.Repeat([]byte{1}, 32)
	priv := ed25519.NewKeyFromSeed(seed)
	id := &ident.Identity{SignPriv: priv, SignPub: priv.Public().(ed25519.PublicKey)}
	sign, noise := bytes.Repeat([]byte{0x11}, 32), bytes.Repeat([]byte{0x22}, 32)
	status := http.StatusOK
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/mesh/vouch" || r.Method != http.MethodPost {
			t.Errorf("unexpected request %s %s", r.Method, r.URL.Path)
		}
		var req struct {
			AccountID      string `json:"accountId"`
			MeshID         string `json:"meshId"`
			MemberSignPub  string `json:"memberSignPub"`
			MemberNoisePub string `json:"memberNoisePub"`
			Name           string `json:"name"`
			By             string `json:"by"`
			TS             uint64 `json:"ts"`
			Proof          string `json:"proof"`
		}
		if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
			t.Error(err)
			return
		}
		proof, err := ident.B64.DecodeString(req.Proof)
		if err != nil || req.AccountID != "acct" || req.MeshID != "mesh" || req.MemberSignPub != ident.B64.EncodeToString(sign) || req.MemberNoisePub != ident.B64.EncodeToString(noise) || req.Name != "member" || req.By != ident.B64.EncodeToString(id.SignPub) || !ed25519.Verify(id.SignPub, VouchMessage("acct", "mesh", sign, noise, req.TS), proof) {
			t.Error("invalid vouch request or proof")
		}
		w.WriteHeader(status)
		switch status {
		case http.StatusOK:
			_, _ = w.Write([]byte(`{"ok":true,"nodeId":"node","activeHosts":2,"maxHosts":3}`))
		case http.StatusConflict:
			_, _ = w.Write([]byte(`{"error":"DEVICE_LIMIT_REACHED","limit":3,"activeHosts":3}`))
		default:
			_, _ = w.Write([]byte(`{"error":"voucher_not_eligible"}`))
		}
	}))
	defer srv.Close()
	cl := New(srv.URL)
	call := func() (*VouchResult, error) {
		return cl.Vouch(context.Background(), id, "acct", "mesh", sign, noise, "member", time.UnixMilli(1765400000000))
	}
	result, err := call()
	if err != nil || result.NodeID != "node" || result.ActiveHosts != 2 {
		t.Fatalf("result=%+v err=%v", result, err)
	}
	status = http.StatusConflict
	_, err = call()
	var limit *DeviceLimitError
	if !errors.As(err, &limit) || limit.Limit != 3 || limit.ActiveHosts != 3 {
		t.Fatalf("limit error=%v", err)
	}
	status = http.StatusForbidden
	_, err = call()
	var denied *VouchError
	if !errors.As(err, &denied) || denied.Code != "voucher_not_eligible" {
		t.Fatalf("denial=%v", err)
	}
}
