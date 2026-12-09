package login_test

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
)

func TestRedeemEarlyAccessStructuredErrors(t *testing.T) {
	id, err := ident.Generate(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Date(2026, 12, 9, 12, 0, 0, 0, time.UTC)

	tests := []struct {
		name   string
		status int
		body   map[string]any
		want   error
	}{
		{
			name:   "410 code field code_revoked",
			status: http.StatusGone,
			body:   map[string]any{"code": "code_revoked"},
			want:   login.ErrRevokedEarlyAccessCode,
		},
		{
			name:   "410 code field code_exhausted",
			status: http.StatusGone,
			body:   map[string]any{"code": "code_exhausted"},
			want:   login.ErrExhaustedEarlyAccessCode,
		},
		{
			name:   "429 rate limited",
			status: http.StatusTooManyRequests,
			body:   map[string]any{"error": "rate_limited"},
			want:   login.ErrRateLimited,
		},
		{
			name:   "401 sign in required",
			status: http.StatusUnauthorized,
			body:   map[string]any{"error": "unauthorized"},
			want:   login.ErrSignInRequired,
		},
	}

	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				w.Header().Set("Content-Type", "application/json")
				w.WriteHeader(tc.status)
				_ = json.NewEncoder(w).Encode(tc.body)
			}))
			defer srv.Close()

			cl := login.New(srv.URL)
			_, err := cl.RedeemEarlyAccessCode(context.Background(), id, "acct_ea_err_1", "", "GOAT-ABCD-1234", now)
			if !errors.Is(err, tc.want) {
				t.Fatalf("err = %v, want %v", err, tc.want)
			}
		})
	}
}
