package relayserver

import (
	"context"
	"crypto/tls"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"strings"
	"time"
)

// Shared plumbing for the push adapters (push_apns.go, push_fcm.go): JWT segment encoding, an HTTP
// client that never follows redirects, bounded reads, and error text that cannot carry a device
// token, a bearer token or key material.

const (
	// pushRespLimit bounds how much of a gateway answer is parsed.
	pushRespLimit = 8 << 10
	// pushDrainLimit bounds how much more is read so the connection can be reused.
	pushDrainLimit = 64 << 10
	// pushMaxCollapseID is APNs' apns-collapse-id limit; FCM gets the same bound.
	pushMaxCollapseID = 64
	// pushMaxBadge matches PushMessage.Badge's documented range.
	pushMaxBadge = 1_000_000
	// pushMaxEventID, pushMaxAlertText bound the opaque id and the fixed alert copy.
	pushMaxEventID   = 256
	pushMaxAlertText = 1024
)

var pushB64 = base64.RawURLEncoding

// pushJWTSegment JSON-encodes v as one base64url JWT segment.
func pushJWTSegment(v any) (string, error) {
	b, err := json.Marshal(v)
	if err != nil {
		return "", err
	}
	return pushB64.EncodeToString(b), nil
}

// pushBlockRedirects makes every redirect come back as the 3xx response itself, so a gateway (or
// anything in front of it) can never send a bearer token or device token to another URL.
func pushBlockRedirects(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }

// pushHTTPClient returns a copy of c (or a fresh default client) that never follows redirects. The
// caller's client is left untouched.
func pushHTTPClient(c *http.Client) *http.Client {
	if c == nil {
		return pushDefaultHTTPClient()
	}
	cp := *c
	cp.CheckRedirect = pushBlockRedirects
	return &cp
}

// pushDefaultHTTPClient is a dedicated HTTP/2-capable client with TLS 1.2+ and bounded timeouts.
func pushDefaultHTTPClient() *http.Client {
	dialer := &net.Dialer{Timeout: 10 * time.Second, KeepAlive: 30 * time.Second}
	tr := &http.Transport{
		Proxy:                 http.ProxyFromEnvironment,
		DialContext:           dialer.DialContext,
		ForceAttemptHTTP2:     true,
		TLSClientConfig:       &tls.Config{MinVersion: tls.VersionTLS12},
		TLSHandshakeTimeout:   10 * time.Second,
		ResponseHeaderTimeout: 20 * time.Second,
		ExpectContinueTimeout: time.Second,
		IdleConnTimeout:       90 * time.Second,
		MaxIdleConns:          64,
		MaxIdleConnsPerHost:   16,
	}
	return &http.Client{Transport: tr, Timeout: 30 * time.Second, CheckRedirect: pushBlockRedirects}
}

// pushReadBody reads at most pushRespLimit bytes of resp's body, drains a bounded remainder so the
// connection can be reused, and closes it.
func pushReadBody(resp *http.Response) []byte {
	b, _ := io.ReadAll(io.LimitReader(resp.Body, pushRespLimit))
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, pushDrainLimit))
	_ = resp.Body.Close()
	return b
}

// pushRequestError turns a transport error into text without the request URL (an APNs URL holds
// the device token). Any secret that still appears in the inner error is replaced. A done ctx is
// reported as its own error so callers can match context.Canceled / DeadlineExceeded.
func pushRequestError(ctx context.Context, prefix string, err error, secrets ...string) error {
	if ctxErr := ctx.Err(); ctxErr != nil {
		return fmt.Errorf("%s: %w", prefix, ctxErr)
	}
	inner := err
	var ue *url.Error
	if errors.As(err, &ue) && ue.Err != nil {
		inner = ue.Err
	}
	msg := inner.Error()
	for _, s := range secrets {
		if s != "" {
			msg = strings.ReplaceAll(msg, s, "[redacted]")
		}
	}
	return fmt.Errorf("%s: request failed: %s", prefix, msg)
}

// pushSafeCode returns s when it is a short gateway reason code ([A-Za-z_], <= 48 bytes, the shape
// of every APNs reason, FCM errorCode, google.rpc status and OAuth error) and "unknown" otherwise,
// so free text or an echoed token (APNs: 64 hex, FCM: contains ':') never lands in an error.
func pushSafeCode(s string) string {
	if s == "" || len(s) > 48 {
		return "unknown"
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c == '_') {
			return "unknown"
		}
	}
	return s
}

// pushBaseURL validates a configured gateway base URL (https, host, no query or fragment, no
// userinfo) and returns it without a trailing slash.
func pushBaseURL(name, raw, def string) (string, error) {
	if raw == "" {
		raw = def
	}
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "https" || u.Host == "" || u.User != nil || u.RawQuery != "" || u.Fragment != "" {
		return "", fmt.Errorf("%s must be an https URL without credentials, query or fragment", name)
	}
	return strings.TrimRight(raw, "/"), nil
}

// pushReadBoundedFile reads a credentials file of at most max bytes. Errors name the path, never the
// contents.
func pushReadBoundedFile(path string, max int64) ([]byte, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	b, err := io.ReadAll(io.LimitReader(f, max+1))
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", path, err)
	}
	if int64(len(b)) > max {
		return nil, fmt.Errorf("%s is larger than %d bytes", path, max)
	}
	if len(b) == 0 {
		return nil, fmt.Errorf("%s is empty", path)
	}
	return b, nil
}

// pushValidateMessage checks the fields both adapters rely on. Errors name the field, never its value.
func pushValidateMessage(m PushMessage) error {
	switch {
	case m.Sealed != nil && !m.Sealed.valid():
		return errors.New("bad sealed envelope")
	case m.Sealed == nil && !ValidPushKind(m.Kind):
		return errors.New("unknown push kind")
	case m.Kind == PushKindDismiss && m.ThreadID == "":
		return errors.New("dismiss needs a thread id")
	case len(m.EventID) > pushMaxEventID:
		return errors.New("event id too long")
	case len(m.Title) > pushMaxAlertText || len(m.Body) > pushMaxAlertText:
		return errors.New("alert text too long")
	case m.TTL <= 0:
		return errors.New("ttl must be positive")
	case m.Badge != nil && (*m.Badge < 0 || *m.Badge > pushMaxBadge):
		return errors.New("badge out of range")
	case len(m.CollapseID) > pushMaxCollapseID:
		return errors.New("collapse id longer than 64 bytes")
	}
	return nil
}

// pushTTLSeconds rounds a positive TTL up to whole seconds.
func pushTTLSeconds(d time.Duration) int64 {
	s := int64(d / time.Second)
	if d%time.Second != 0 {
		s++
	}
	if s < 1 {
		s = 1
	}
	return s
}
