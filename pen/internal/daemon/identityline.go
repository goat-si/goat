package daemon

import (
	"errors"
	"fmt"
	"strconv"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/login"
)

// The identity line J for a caller that is not a member (contract "Identity line forms"). Every value comes from
// an identifier alphabet, so none needs escaping; a value that does not is refused rather than escaped.

// validWebAcctID reports a derived same-account browser client id: "web-acct:" followed by 16 lowercase hex chars.
func validWebAcctID(s string) bool {
	hexPart, ok := strings.CutPrefix(s, "web-acct:")
	if !ok || len(hexPart) != 16 {
		return false
	}
	for i := 0; i < len(hexPart); i++ {
		c := hexPart[i]
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')) {
			return false
		}
	}
	return true
}

// clientIdentityLine renders J for the client key noisePub with id (listed phone or account-verified browser client).
func clientIdentityLine(meshID, self, id, noisePub, name string, accountVerified bool) ([]byte, error) {
	if err := lineHead(meshID, self, name); err != nil {
		return nil, err
	}
	if accountVerified {
		if !validWebAcctID(id) {
			return nil, fmt.Errorf("account-verified client id %q is invalid", id)
		}
	} else if !validID(id) {
		return nil, fmt.Errorf("client id %q is not 26 base32 characters", id)
	}
	if _, ok := decodeKey32(noisePub); !ok {
		return nil, errors.New("the client key is not canonical base64url")
	}
	if accountVerified {
		return []byte(`{"v":1,"mesh":"` + meshID + `","self":"` + self + `","client":{"id":"` + id + `","noisePub":"` + noisePub +
			`","accountVerified":true},"stream":"` + name + `"}`), nil
	}
	return []byte(`{"v":1,"mesh":"` + meshID + `","self":"` + self + `","client":{"id":"` + id + `","noisePub":"` + noisePub +
		`"},"stream":"` + name + `"}`), nil
}

// pairingIdentityLine renders J for a pairing handshake on invite, from the initiator key noisePub, with its sas.
func pairingIdentityLine(meshID, self, invite, noisePub, sas, name string) ([]byte, error) {
	if err := lineHead(meshID, self, name); err != nil {
		return nil, err
	}
	if !validInviteID(invite) {
		return nil, errors.New("the invite id is not 16 canonical base64url characters")
	}
	for _, k := range []string{noisePub, sas} {
		if _, ok := decodeKey32(k); !ok {
			return nil, errors.New("a pairing key or sas is not canonical base64url")
		}
	}
	return []byte(`{"v":1,"mesh":"` + meshID + `","self":"` + self + `","pairing":{"invite":"` + invite + `","noisePub":"` +
		noisePub + `","sas":"` + sas + `"},"stream":"` + name + `"}`), nil
}

func lineHead(meshID, self, name string) error {
	if !validID(meshID) || !validID(self) {
		return errors.New("a mesh or node id is not 26 base32 characters")
	}
	if !ValidServiceName(name) {
		return errors.New("the service name is outside its alphabet")
	}
	return nil
}

// validTempWebID reports a safe ASCII identifier for temporary web session/grant/nonce IDs:
// 1 to 64 characters from [A-Za-z0-9_-].
func validTempWebID(s string) bool {
	if len(s) < 1 || len(s) > 64 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		ok := (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '_'
		if !ok {
			return false
		}
	}
	return true
}

// tempWebIdentityLine renders the mutually exclusive v:2 identity line J for an ephemeral temporary
// web session (pure ASCII, exact field order, NO "client" or "accountVerified" key). Older v:1
// hosts reject v:2 fail-closed (NotCanonical).
func tempWebIdentityLine(
	meshID, self, sessionID, noisePub, origin string,
	expiresAtMs, idleTimeoutMs uint64,
	approverPhoneID, name string,
) ([]byte, error) {
	if err := lineHead(meshID, self, name); err != nil {
		return nil, err
	}
	if !validTempWebID(sessionID) {
		return nil, fmt.Errorf("temp web sessionId %q is invalid", sessionID)
	}
	if _, ok := decodeKey32(noisePub); !ok {
		return nil, errors.New("the temp web key is not canonical base64url")
	}
	if !login.ValidTempWebOrigin(origin, true) {
		return nil, fmt.Errorf("temp web origin %q is invalid", origin)
	}
	if expiresAtMs == 0 || idleTimeoutMs == 0 || expiresAtMs > maxSafeInteger || idleTimeoutMs > maxSafeInteger {
		return nil, errors.New("temp web expiry or idle timeout is out of range")
	}
	if !validID(approverPhoneID) {
		return nil, fmt.Errorf("approver phone id %q is not 26 base32 characters", approverPhoneID)
	}
	return []byte(`{"v":2,"mesh":"` + meshID + `","self":"` + self + `","tempWeb":{"sessionId":"` + sessionID +
		`","noisePub":"` + noisePub + `","origin":"` + origin + `","expiresAtMs":` + strconv.FormatUint(expiresAtMs, 10) +
		`,"idleTimeoutMs":` + strconv.FormatUint(idleTimeoutMs, 10) + `,"approverPhoneId":"` + approverPhoneID +
		`"},"stream":"` + name + `"}`), nil
}

// validInviteID reports 16 canonical base64url characters (12 bytes), the service invite id.
func validInviteID(s string) bool {
	if len(s) != 16 {
		return false
	}
	b, err := strictB64.DecodeString(s)
	return err == nil && len(b) == 12
}
