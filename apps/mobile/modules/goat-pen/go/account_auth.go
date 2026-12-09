package penbridge

import (
	"errors"
	"sync"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// PhoneAdmissionListener receives lifecycle updates for a zero-trust mobile account admission request.
// Every parameter type is gomobile-compatible.
type PhoneAdmissionListener interface {
	OnQueued(queuedJSON string)
	OnAdmitted(admittedJSON string)
	OnDenied(reason string)
	OnError(code string)
}

type phoneAdmissionListenerAdapter struct {
	listener PhoneAdmissionListener
}

func (a phoneAdmissionListenerAdapter) OnQueued(queuedJSON string) {
	if a.listener != nil {
		a.listener.OnQueued(queuedJSON)
	}
}

func (a phoneAdmissionListenerAdapter) OnAdmitted(admittedJSON string) {
	if a.listener != nil {
		a.listener.OnAdmitted(admittedJSON)
	}
}

func (a phoneAdmissionListenerAdapter) OnDenied(reason string) {
	if a.listener != nil {
		a.listener.OnDenied(reason)
	}
}

func (a phoneAdmissionListenerAdapter) OnError(code string) {
	if a.listener != nil {
		a.listener.OnError(code)
	}
}

// PhoneAdmission wraps a mobile.PhoneAdmission handle for Swift and Kotlin lifecycle management.
type PhoneAdmission struct {
	mu       sync.Mutex
	adm      *mobile.PhoneAdmission
	canceled bool
}

// Cancel aborts the in-flight phone account admission stream.
func (p *PhoneAdmission) Cancel() {
	p.mu.Lock()
	if p.canceled {
		p.mu.Unlock()
		return
	}
	p.canceled = true
	adm := p.adm
	p.adm = nil
	p.mu.Unlock()
	if adm != nil {
		adm.Cancel()
	}
}

// NormalizePenDeviceName normalizes a display name into a valid Pen stream/device name.
func NormalizePenDeviceName(raw string) string {
	return mobile.NormalizePenDeviceName(raw)
}

// SignDeviceStartProof produces the Ed25519 proof for POST /v1/device/start.
func SignDeviceStartProof(id *mobile.Identity, name string) (string, error) {
	return mobile.SignDeviceStartProof(id, name)
}

// SignDevicePollProof produces the Ed25519 proof for POST /v1/device/token.
func SignDevicePollProof(id *mobile.Identity, deviceCode string) (string, error) {
	return mobile.SignDevicePollProof(id, deviceCode)
}

// VerifyLoginToken cryptographically verifies a /v1/device/token response against anchored /v1/keys.
func VerifyLoginToken(id *mobile.Identity, loginURL, provider, keysJSON, tokenJSON string, nowUnixSec int64) (string, error) {
	return mobile.VerifyLoginToken(id, loginURL, provider, keysJSON, tokenJSON, nowUnixSec)
}

// RequestPhoneAccountAdmission opens a dedicated Noise_IK KindAccount (account-phone) stream to node
// and waits for explicit 1-click Desktop SAS approval before emitting admitted device details.
func RequestPhoneAccountAdmission(
	id *mobile.Identity,
	node *mobile.Node,
	assertionJSON, phoneName, platform, appVersion string,
	timeoutMs int,
	listener PhoneAdmissionListener,
) (*PhoneAdmission, error) {
	if id == nil || node == nil {
		return nil, errors.New("penbridge: identity and node are required")
	}
	var mListener mobile.PhoneAdmissionListener
	if listener != nil {
		mListener = phoneAdmissionListenerAdapter{listener: listener}
	}
	adm, err := mobile.RequestPhoneAccountAdmission(id, node, assertionJSON, phoneName, platform, appVersion, timeoutMs, mListener)
	if err != nil {
		return nil, err
	}
	return &PhoneAdmission{adm: adm}, nil
}
