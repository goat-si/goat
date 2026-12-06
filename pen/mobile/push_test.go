package mobile

import (
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
)

func TestPushDeviceRefusesRedirectsWithoutLeakingHeadersOrBody(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	accountID := "acct_push_redirect"
	deviceID := "iphone-redirect-01"
	secretToken := "apns-secret-live-token-9999"

	var targetHits atomic.Int32
	targetSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		targetHits.Add(1)
		body, _ := io.ReadAll(r.Body)
		t.Errorf("redirect target must never receive request: method=%s sig=%q body=%q", r.Method, r.Header.Get("X-Pen-Signature"), string(body))
		w.WriteHeader(http.StatusOK)
	}))
	defer targetSrv.Close()

	for _, status := range []int{http.StatusTemporaryRedirect, http.StatusPermanentRedirect, http.StatusFound} {
		redirectSrv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			http.Redirect(w, r, targetSrv.URL+"/steal", status)
		}))

		if _, err := RegisterPushDevice(phone, redirectSrv.URL, accountID, deviceID, PushPlatformIOS, secretToken, PushEnvProduction, 5000); err == nil {
			redirectSrv.Close()
			t.Fatalf("status %d: RegisterPushDevice followed redirect instead of failing", status)
		}
		if err := UnregisterPushDevice(phone, redirectSrv.URL, accountID, deviceID, 5000); err == nil {
			redirectSrv.Close()
			t.Fatalf("status %d: UnregisterPushDevice followed redirect instead of failing", status)
		}
		redirectSrv.Close()
	}

	if got := targetHits.Load(); got != 0 {
		t.Fatalf("redirect target received %d request(s), want 0", got)
	}
}

func TestPushDeviceErrorBodyTruncated(t *testing.T) {
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal(err)
	}
	bigBody := strings.Repeat("E", 8192)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusInternalServerError)
		_, _ = w.Write([]byte(bigBody))
	}))
	defer srv.Close()

	_, err = RegisterPushDevice(phone, srv.URL, "acct_push_trunc", "dev-01", PushPlatformIOS, "tok-1", PushEnvProduction, 5000)
	if err == nil {
		t.Fatal("expected error from 500 register response")
	}
	if !strings.Contains(err.Error(), "...(truncated)") || len(err.Error()) > 700 {
		t.Fatalf("register error body not bounded: len=%d err=%q", len(err.Error()), err.Error()[:min(len(err.Error()), 120)])
	}

	err = UnregisterPushDevice(phone, srv.URL, "acct_push_trunc", "dev-01", 5000)
	if err == nil {
		t.Fatal("expected error from 500 unregister response")
	}
	if !strings.Contains(err.Error(), "...(truncated)") || len(err.Error()) > 700 {
		t.Fatalf("unregister error body not bounded: len=%d err=%q", len(err.Error()), err.Error()[:min(len(err.Error()), 120)])
	}
}
