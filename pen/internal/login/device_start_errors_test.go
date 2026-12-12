package login_test

import (
	"context"
	"crypto/rand"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
)

// #5588: a throttled device start surfaced as "login service answered 429: <raw body>", which the host could not tell
// from any other refusal; it is now ErrRateLimited, which the host answers 429 rate_limited.
func TestDeviceStartRateLimitedIsErrRateLimited(t *testing.T) {
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/device/start" {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("Retry-After", "30")
		w.WriteHeader(http.StatusTooManyRequests)
		_, _ = w.Write([]byte(`{"error":"rate_limited"}`))
	}))
	defer srv.Close()
	for _, provider := range []string{login.ProviderGoogle, login.ProviderGitHub} {
		_, err := login.New(srv.URL).StartWithProvider(context.Background(), id, "studio", provider)
		if !errors.Is(err, login.ErrRateLimited) {
			t.Fatalf("%s: err = %v, want ErrRateLimited", provider, err)
		}
	}
}
