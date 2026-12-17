package phoneoracle

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
)

// LoginDeviceName is the device name a phone signs in with: deviceName lowercased to letters, digits and single
// dashes, at most 28 characters, or "mobile-phone" when nothing valid is left.
func LoginDeviceName(deviceName string) string {
	var b strings.Builder
	lastDash := false
	for _, r := range strings.ToLower(strings.TrimSpace(deviceName)) {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
			lastDash = false
		} else if (r == '-' || r == '_' || r == '.' || r == ' ') && b.Len() > 0 && !lastDash {
			b.WriteByte('-')
			lastDash = true
		}
		if b.Len() >= 28 {
			break
		}
	}
	slug := strings.Trim(b.String(), "-._")
	if slug == "" || !ident.ValidName(slug) {
		return "mobile-phone"
	}
	return slug
}

// OfferedMember is a machine on the account mesh a signed-in phone is offered, with the relays it may dial it on.
type OfferedMember struct {
	NodeID   string   `json:"nodeId"`
	Name     string   `json:"name"`
	NoisePub string   `json:"noisePub"`
	Relays   []string `json:"relays"`
}

// SignIn is a phone's verified sign-in: the account, the login assertion bound to the phone's keys (JSON), and the
// mesh members it is offered (nil when none).
type SignIn struct {
	AccountID     string
	Sub           string
	Email         string
	Provider      string
	AssertionJSON string
	Entitlement   string
	MeshID        string
	Members       []OfferedMember
}

// VerifySignIn checks a login token as a phone must before trusting it: the assertion verifies under the token's
// login key, is bound to id's signing and Noise keys, was issued by issuer and names the token's account. Each
// offered member gets channelRelays (the build's allowlist).
func VerifySignIn(id *ident.Identity, issuer string, tok *login.Token, channelRelays []string) (*SignIn, error) {
	if tok.Assertion == nil {
		return nil, errors.New("mobile: token missing assertion")
	}
	if err := tok.Assertion.Verify(tok.LoginKey); err != nil {
		return nil, fmt.Errorf("mobile: invalid login assertion signature: %w", err)
	}
	acctMatches := tok.Assertion.A.Sub == tok.Account.Sub ||
		(tok.Account.CanonicalAccountID() != "" && tok.Assertion.A.CanonicalAccountID() == tok.Account.CanonicalAccountID())
	if !tok.Assertion.ForKeys(id.SignPub, id.NoisePub) || tok.Assertion.A.Iss != issuer || !acctMatches {
		return nil, errors.New("mobile: login assertion not bound to this device, service, or account")
	}
	assertionBytes, err := json.Marshal(tok.Assertion)
	if err != nil {
		return nil, err
	}
	defer zero(assertionBytes)

	out := &SignIn{
		AccountID:     tok.Account.CanonicalAccountID(),
		Sub:           tok.Account.Sub,
		Email:         tok.Account.Email,
		AssertionJSON: string(assertionBytes),
		Entitlement:   strings.TrimSpace(tok.Entitlement),
	}
	if tok.Mesh != nil {
		out.MeshID = tok.Mesh.MeshID
		for _, m := range tok.Mesh.Members {
			if m.NodeID == "" || m.NoisePub == "" {
				continue
			}
			name := strings.TrimSpace(m.Name)
			if name == "" {
				name = m.NodeID
			}
			out.Members = append(out.Members, OfferedMember{
				NodeID:   m.NodeID,
				Name:     name,
				NoisePub: m.NoisePub,
				Relays:   append([]string(nil), channelRelays...),
			})
		}
	}
	if out.AccountID == "" {
		out.AccountID = tok.Account.Sub
	}
	out.Provider = strings.ToLower(strings.TrimSpace(tok.Account.Provider))
	if out.Provider != login.ProviderGitHub && out.Provider != login.ProviderApple {
		out.Provider = login.ProviderGoogle
	}
	return out, nil
}

// StartDeviceLogin starts a signed device login for id at loginURL (login.DefaultURL when empty) with provider
// (Google when empty).
func StartDeviceLogin(ctx context.Context, id *ident.Identity, loginURL, provider, deviceName string) (login.Start, error) {
	prov := strings.ToLower(strings.TrimSpace(provider))
	if prov == "" {
		prov = login.ProviderGoogle
	}
	return login.New(strings.TrimSpace(loginURL)).StartWithProvider(ctx, id, LoginDeviceName(deviceName), prov)
}

// PollDeviceLogin polls a device login once: nil while it is pending, else the verified sign-in.
func PollDeviceLogin(ctx context.Context, id *ident.Identity, loginURL, deviceCode string, channelRelays []string) (*SignIn, error) {
	client := login.New(strings.TrimSpace(loginURL))
	tok, _, err := client.Poll(ctx, id, strings.TrimSpace(deviceCode))
	if err != nil || tok == nil {
		return nil, err
	}
	return VerifySignIn(id, client.URL, tok, channelRelays)
}
