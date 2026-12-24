// Package logintest is an in-process login service (contract "Accounts") for hermetic tests: the
// device flow without Google (a test approves a code as the person would), assertions and the
// registry.
package logintest

import (
	"crypto/ed25519"
	"crypto/rand"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/strictjson"
)

// Device is a started device flow.
type Device struct {
	UserCode string
	Name     string
	Provider string
	SignPub  []byte
	NoisePub []byte
}

type device struct {
	Device
	code     string
	created  time.Time
	intent   string
	lastPoll time.Time
	state    string // pending, approved, denied, done
	acct     login.Account
}

type entry struct {
	meshID    string
	nodes     map[string]login.OfferedMember
	vouchedBy map[string]string
}

// Server is a fake login service.
type Server struct {
	URL string
	// MinPoll is the shortest gap between polls before slow_down (2 s); tests set 0.
	MinPoll time.Duration
	// Interval is the poll interval (seconds) returned by /v1/device/start (defaults to 2 when <= 0).
	Interval int
	// AutoApprove, when set, approves every started device for this account at once.
	AutoApprove *login.Account
	clock       atomic.Pointer[func() time.Time]
	// ForgetStatus, when set, is the HTTP status every forget answers (503 as a service that is down,
	// 401 as one that refuses for clock skew).
	ForgetStatus atomic.Int32
	// DeleteStatus, when set, overrides the HTTP status for DELETE /v1/account (e.g. 409 or 503).
	DeleteStatus atomic.Int32
	// OmitOfferedMesh, when true, omits the mesh field from /v1/device/token even when the account
	// already has a registered mesh (modeling the race where another machine registers between token
	// issuance and /v1/mesh/register).
	OmitOfferedMesh bool
	// FleetReset makes the service offer POST /v1/account/fleet/reset (and name the capability in its token answers).
	FleetReset bool
	// RecoveryCode, when set, is what a fleet reset must carry.
	RecoveryCode string
	// OnFleetReset, when set, runs while a valid fleet reset waits for its answer, before the service acts on it.
	OnFleetReset func()
	// FleetResetUnregistered makes a fleet reset stop before it registers the machine (409 reset_applied_sign_in_again).
	FleetResetUnregistered atomic.Bool
	// LoseFleetResetAnswer makes the service act on a fleet reset and then answer 502.
	LoseFleetResetAnswer atomic.Bool
	// AllowLoopbackWebQROrigin permits http://127.0.0.1 / http://localhost origins in /v1/web/qr/start.
	AllowLoopbackWebQROrigin bool

	mu                  sync.Mutex
	entitlement         string
	registerEntitlement string
	refreshEntitlement  func(accountID, nodeID string) (string, int64)
	refreshCalls        atomic.Int64
	keys                []ed25519.PrivateKey
	devices             map[string]*device
	byUser              map[string]*device
	registry            map[string]*entry
	forgotAt            map[string]int64
	maxHosts            map[string]int
	used                map[string]bool
	resetFor            map[string]bool                 // assertion hashes of fleet_reset sign-ins
	displaced           map[string]login.DisplacedError // node ids a reset took off their account
	fleetResets         atomic.Int64
	resetAt             map[string]time.Time // account id -> its last fleet reset
	names               map[string]string    // assertion hash -> device name
	appleTokens         map[string]login.Account
	deletedAccts        map[string]bool
	deletingAccts       map[string]bool
	eaCodes             map[string]*EarlyAccessCode
	eaAccounts          map[string]login.EarlyAccessStatus
	eaTokens            map[string]string // bearer token -> accountID
	webQR               map[string]*webQRChallenge
	webQRIssued         []int64
	webRevoked          map[string]bool
	started             chan Device
	forgot              chan string
	deleted             chan string
	attempts            chan int
	http                *httptest.Server
}

// New builds an unstarted fake with a fresh login key.
func New() *Server {
	_, priv, _ := ed25519.GenerateKey(rand.Reader)
	return &Server{MinPoll: 2 * time.Second, keys: []ed25519.PrivateKey{priv},
		devices: map[string]*device{}, byUser: map[string]*device{}, registry: map[string]*entry{}, forgotAt: map[string]int64{}, maxHosts: map[string]int{},
		used: map[string]bool{}, resetFor: map[string]bool{}, resetAt: map[string]time.Time{}, displaced: map[string]login.DisplacedError{}, names: map[string]string{}, appleTokens: map[string]login.Account{},
		deletedAccts: map[string]bool{}, deletingAccts: map[string]bool{},
		eaCodes: map[string]*EarlyAccessCode{}, eaAccounts: map[string]login.EarlyAccessStatus{},
		eaTokens: map[string]string{}, webQR: map[string]*webQRChallenge{}, webRevoked: map[string]bool{},
		started: make(chan Device, 64), forgot: make(chan string, 64), deleted: make(chan string, 64),
		attempts: make(chan int, 64)}
}

// SetMaxHosts sets the account's vouch capacity for tests.
func (s *Server) SetMaxHosts(accountID string, max int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.maxHosts[accountID] = max
}

// Start serves on 127.0.0.1 and sets URL.
func (s *Server) Start() {
	s.http = httptest.NewServer(s)
	s.URL = s.http.URL
}

// Close stops serving.
func (s *Server) Close() {
	if s.http != nil {
		s.http.Close()
	}
}

// Started delivers each device flow as it starts.
func (s *Server) Started() <-chan Device { return s.started }

// Forgotten delivers the nodeId of each node a forget removed.
func (s *Server) Forgotten() <-chan string { return s.forgot }

// ForgetAttempts delivers the HTTP status of each forget request.
func (s *Server) ForgetAttempts() <-chan int { return s.attempts }

// DeletedAccounts delivers each accountId deleted via DELETE /v1/account.
func (s *Server) DeletedAccounts() <-chan string { return s.deleted }

// SetEntitlement configures an optional signed relay entitlement JWT returned in /v1/device/token
// and /v1/apple/signin responses.
func (s *Server) SetEntitlement(tok string) {
	s.mu.Lock()
	s.entitlement = tok
	s.mu.Unlock()
}

// SetRegisterEntitlement configures an optional post-register entitlement JWT returned by
// POST /v1/mesh/register (simulating goat-cloud minting a relayAllowed:true token after register).
func (s *Server) SetRegisterEntitlement(tok string) {
	s.mu.Lock()
	s.registerEntitlement = tok
	s.mu.Unlock()
}

// SetRefreshEntitlement configures a handler for POST /v1/entitlement/refresh PoP requests.
func (s *Server) SetRefreshEntitlement(fn func(accountID, nodeID string) (string, int64)) {
	s.mu.Lock()
	s.refreshEntitlement = fn
	s.mu.Unlock()
}

// RefreshCalls returns the number of verified POST /v1/entitlement/refresh calls received.
func (s *Server) RefreshCalls() int64 { return s.refreshCalls.Load() }

// RegisterAppleToken registers a mock Apple identityToken -> Account mapping for tests.
func (s *Server) RegisterAppleToken(identityToken string, acct login.Account) {
	s.mu.Lock()
	s.appleTokens[identityToken] = acct
	s.mu.Unlock()
}

// SetAccountDeleting marks accountID as currently deleting (triggers 409 account_deleting).
func (s *Server) SetAccountDeleting(accountID string, deleting bool) {
	s.mu.Lock()
	if deleting {
		s.deletingAccts[accountID] = true
	} else {
		delete(s.deletingAccts, accountID)
	}
	s.mu.Unlock()
}

// RegisterNode seeds accountID in the test registry with id as an authorized node key.
func (s *Server) RegisterNode(accountID, meshID string, id *ident.Identity, name string) {
	if meshID == "" {
		meshID = "testmesh000000000000000000"
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	delete(s.deletedAccts, accountID)
	e := s.registry[accountID]
	if e == nil {
		e = &entry{meshID: meshID, nodes: map[string]login.OfferedMember{}}
		s.registry[accountID] = e
	}
	nodeID := id.NodeID()
	e.nodes[nodeID] = login.OfferedMember{
		NodeID:   nodeID,
		SignPub:  ident.B64.EncodeToString(id.SignPub),
		NoisePub: ident.B64.EncodeToString(id.NoisePub),
		Name:     name,
	}
}

// Key is the current login key.
func (s *Server) Key() login.Key {
	s.mu.Lock()
	defer s.mu.Unlock()
	return keyOf(s.keys[len(s.keys)-1])
}

// Signer is the current login key's private half (tests mint assertions with it).
func (s *Server) Signer() ed25519.PrivateKey {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.keys[len(s.keys)-1]
}

// Rotate adds a new current key; the old ones stay listed.
func (s *Server) Rotate() login.Key {
	_, priv, _ := ed25519.GenerateKey(rand.Reader)
	s.mu.Lock()
	s.keys = append(s.keys, priv)
	s.mu.Unlock()
	return keyOf(priv)
}

func keyOf(priv ed25519.PrivateKey) login.Key {
	pub := priv.Public().(ed25519.PublicKey)
	return login.Key{Kid: login.Kid(pub), Pub: ident.B64.EncodeToString(pub)}
}

// Approve finishes the sign-in for userCode as acct (the person typed the code and confirmed).
func (s *Server) Approve(userCode string, acct login.Account) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	d := s.byUser[userCode]
	if d == nil || d.state != "pending" {
		return false
	}
	d.state, d.acct = "approved", acct
	return true
}

// Deny ends the sign-in for userCode as denied.
func (s *Server) Deny(userCode string) bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	d := s.byUser[userCode]
	if d == nil || d.state != "pending" {
		return false
	}
	d.state = "denied"
	return true
}

// Reset removes the account's mesh and nodes: the operator reset of an account's fleet registration (issue #6233). The
// real login service offers no self-service reset yet; key is the account's canonical id (its sub without one).
func (s *Server) Reset(sub string) {
	s.mu.Lock()
	delete(s.registry, sub)
	s.mu.Unlock()
}

// Registry is the account's mesh id and nodes.
func (s *Server) Registry(sub string) (string, []login.OfferedMember) {
	s.mu.Lock()
	defer s.mu.Unlock()
	e := s.registry[sub]
	if e == nil {
		return "", nil
	}
	return e.meshID, offered(e)
}

func offered(e *entry) []login.OfferedMember {
	out := make([]login.OfferedMember, 0, len(e.nodes))
	for _, m := range e.nodes {
		out = append(out, m)
	}
	return out
}

// Issue mints an assertion with the current key (tests use it for forged or skewed cases).
func (s *Server) Issue(sub, email string, signPub, noisePub []byte, at time.Time) *login.Assertion {
	a, _ := login.Issue(s.Signer(), s.URL, sub, email, signPub, noisePub, at)
	return a
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if r.Method == http.MethodGet && r.URL.Path == "/v1/keys" {
		s.mu.Lock()
		keys := make([]login.Key, 0, len(s.keys))
		for _, k := range s.keys {
			keys = append(keys, keyOf(k))
		}
		s.mu.Unlock()
		reply(w, http.StatusOK, map[string]any{"keys": keys})
		return
	}
	if r.Method == http.MethodGet && r.URL.Path == "/v1/early-access/status" {
		s.earlyAccessStatus(w, r)
		return
	}
	if r.Method == http.MethodDelete && r.URL.Path == "/v1/account" {
		body := http.MaxBytesReader(w, r.Body, 16<<10)
		if code := int(s.DeleteStatus.Load()); code != 0 {
			if code == http.StatusConflict {
				reply(w, code, map[string]string{"error": "account_deleting", "message": "account deletion already in progress"})
				return
			}
			reply(w, code, map[string]string{"error": http.StatusText(code)})
			return
		}
		s.deleteAccount(w, body)
		return
	}
	if r.Method != http.MethodPost {
		http.NotFound(w, r)
		return
	}
	body := http.MaxBytesReader(w, r.Body, 16<<10)
	switch r.URL.Path {
	case "/v1/device/start":
		s.start(w, body)
	case "/v1/device/token":
		s.token(w, body)
	case "/v1/apple/signin":
		s.appleSignIn(w, body)
	case "/v1/account/fleet/reset":
		s.fleetReset(w, body)
	case "/v1/mesh/register":
		s.register(w, body)
	case "/v1/mesh/vouch":
		s.vouch(w, body)
	case "/v1/mesh/forget":
		if code := int(s.ForgetStatus.Load()); code != 0 {
			s.attempt(code)
			reply(w, code, map[string]string{"error": http.StatusText(code)})
			return
		}
		s.forget(w, body)
	case "/v1/early-access/redeem":
		s.redeemEarlyAccess(w, r, body)
	case "/v1/entitlement/refresh":
		s.refreshEntitlementHandler(w, r, body)
	case "/v1/web/qr/start":
		s.webQRStart(w, r, body)
	case "/v1/web/qr/inspect":
		s.webQRInspect(w, body)
	case "/v1/web/qr/approve":
		s.webQRApprove(w, body)
	case "/v1/web/qr/poll":
		s.webQRPoll(w, body)
	case "/v1/web/sessions/revoke":
		s.webSessionsRevoke(w, body)
	default:
		http.NotFound(w, r)
	}
}

func reply(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	json.NewEncoder(w).Encode(v)
}

func decode(r interface{ Read([]byte) (int, error) }, v any) bool {
	var raw json.RawMessage
	if json.NewDecoder(r).Decode(&raw) != nil {
		return false
	}
	return strictjson.Unmarshal(raw, v) == nil
}

func randCode(n int) string {
	const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ" // Crockford base32
	b := make([]byte, n)
	rand.Read(b)
	for i := range b {
		b[i] = alphabet[int(b[i])%32]
	}
	return string(b)
}

func (s *Server) start(w http.ResponseWriter, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		SignPub  string `json:"signPub"`
		NoisePub string `json:"noisePub"`
		Name     string `json:"name"`
		Proof    string `json:"proof"`
		Provider string `json:"provider,omitempty"`
		Intent   string `json:"intent,omitempty"`
	}
	if !decode(r, &in) || (in.Intent != "" && (in.Intent != login.IntentFleetReset || !s.FleetReset)) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad request"})
		return
	}
	if in.Provider != "" && in.Provider != login.ProviderGoogle && in.Provider != login.ProviderGitHub {
		reply(w, http.StatusBadRequest, map[string]string{"error": "unsupported provider"})
		return
	}
	sp, err1 := ident.DecodeKey(in.SignPub)
	np, err2 := ident.DecodeKey(in.NoisePub)
	proof, err3 := ident.B64.DecodeString(in.Proof)
	if err1 != nil || err2 != nil || err3 != nil || !ident.ValidName(in.Name) ||
		!ed25519.Verify(sp, login.StartMessage(sp, np, in.Name), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad proof"})
		return
	}
	raw := make([]byte, 32)
	rand.Read(raw)
	user := randCode(8)
	d := &device{Device: Device{UserCode: user[:4] + "-" + user[4:], Name: in.Name, Provider: in.Provider, SignPub: sp, NoisePub: np},
		code: ident.B64.EncodeToString(raw), created: s.now(), state: "pending", intent: in.Intent}
	s.mu.Lock()
	s.devices[d.code] = d
	s.byUser[d.UserCode] = d
	if s.AutoApprove != nil {
		d.state, d.acct = "approved", *s.AutoApprove
	}
	s.mu.Unlock()
	select {
	case s.started <- d.Device:
	default:
	}
	uri := s.URL + "/device"
	var uriComplete string
	if in.Provider == login.ProviderGitHub {
		uri = s.URL + "/github/device"
		uriComplete = uri + "?user_code=" + d.UserCode
	}
	interval := s.Interval
	if interval < 1 {
		interval = 2
	}
	reply(w, http.StatusOK, login.Start{
		DeviceCode:              d.code,
		UserCode:                d.UserCode,
		VerificationURI:         uri,
		VerificationURIComplete: uriComplete,
		Provider:                in.Provider,
		Interval:                interval,
		ExpiresIn:               600,
	})
}

func (s *Server) token(w http.ResponseWriter, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		DeviceCode string `json:"deviceCode"`
		Proof      string `json:"proof"`
	}
	if !decode(r, &in) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad request"})
		return
	}
	now := s.now()
	s.mu.Lock()
	defer s.mu.Unlock()
	d := s.devices[in.DeviceCode]
	proof, _ := ident.B64.DecodeString(in.Proof)
	if d == nil || !ed25519.Verify(d.SignPub, login.PollMessage(in.DeviceCode), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad proof"})
		return
	}
	if !d.lastPoll.IsZero() && now.Sub(d.lastPoll) < s.MinPoll {
		d.lastPoll = now
		reply(w, http.StatusTooManyRequests, map[string]string{"status": "slow_down"})
		return
	}
	d.lastPoll = now
	if now.Sub(d.created) >= 600*time.Second || d.state == "done" {
		reply(w, http.StatusGone, map[string]string{"status": "expired"})
		return
	}
	switch d.state {
	case "pending":
		reply(w, http.StatusPreconditionRequired, map[string]string{"status": "pending"})
		return
	case "denied":
		reply(w, http.StatusForbidden, map[string]string{"status": "denied"})
		return
	}
	if at, ok := s.resetAt[d.acct.AccountID]; ok && !d.created.After(at) {
		reply(w, http.StatusGone, map[string]string{"status": "expired", "error": "fleet_reset_superseded"})
		return
	}
	d.state = "done"
	priv := s.keys[len(s.keys)-1]
	provider := d.acct.Provider
	if provider == "" {
		provider = d.Provider
	}
	a, err := login.IssueWithAccount(priv, s.URL, d.acct.Sub, d.acct.Email, d.acct.AccountID, provider, d.SignPub, d.NoisePub, now)
	if err != nil {
		reply(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	s.names[a.Hash()] = d.Name
	if d.intent == login.IntentFleetReset {
		s.resetFor[a.Hash()] = true
	}
	var m *login.OfferedMesh
	if !s.OmitOfferedMesh {
		if e := s.registry[d.acct.CanonicalAccountID()]; e != nil {
			m = &login.OfferedMesh{MeshID: e.meshID, Members: offered(e)}
		} else if e := s.registry[d.acct.Sub]; e != nil {
			m = &login.OfferedMesh{MeshID: e.meshID, Members: offered(e)}
		}
	}
	reply(w, http.StatusOK, login.Token{Assertion: a, Account: d.acct, LoginKey: keyOf(priv), Mesh: m, Entitlement: s.entitlement,
		Capabilities: login.Capabilities{FleetReset: s.FleetReset}})
}

func (s *Server) appleSignIn(w http.ResponseWriter, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		SignPub           string `json:"signPub"`
		NoisePub          string `json:"noisePub"`
		Name              string `json:"name"`
		IdentityToken     string `json:"identityToken"`
		AuthorizationCode string `json:"authorizationCode,omitempty"`
		Nonce             string `json:"nonce,omitempty"`
		Proof             string `json:"proof"`
	}
	if !decode(r, &in) || in.IdentityToken == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad request"})
		return
	}
	sp, err1 := ident.DecodeKey(in.SignPub)
	np, err2 := ident.DecodeKey(in.NoisePub)
	proof, err3 := ident.B64.DecodeString(in.Proof)
	if err1 != nil || err2 != nil || err3 != nil || !ident.ValidName(in.Name) ||
		!ed25519.Verify(sp, login.AppleSignInMessage(sp, np, in.Name, in.IdentityToken, in.Nonce), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad proof"})
		return
	}
	now := s.now()
	s.mu.Lock()
	defer s.mu.Unlock()
	acct, ok := s.appleTokens[in.IdentityToken]
	if !ok {
		reply(w, http.StatusForbidden, map[string]string{"error": "denied"})
		return
	}
	if s.deletingAccts[acct.CanonicalAccountID()] {
		reply(w, http.StatusConflict, map[string]string{"error": "account_deleting", "existingAccountId": acct.CanonicalAccountID(), "provider": login.ProviderApple})
		return
	}
	priv := s.keys[len(s.keys)-1]
	provider := acct.Provider
	if provider == "" {
		provider = login.ProviderApple
	}
	a, err := login.IssueWithAccount(priv, s.URL, acct.Sub, acct.Email, acct.AccountID, provider, sp, np, now)
	if err != nil {
		reply(w, http.StatusInternalServerError, map[string]string{"error": err.Error()})
		return
	}
	s.names[a.Hash()] = in.Name
	var m *login.OfferedMesh
	if e := s.registry[acct.CanonicalAccountID()]; e != nil {
		m = &login.OfferedMesh{MeshID: e.meshID, Members: offered(e)}
	}
	reply(w, http.StatusOK, login.Token{Assertion: a, Account: acct, LoginKey: keyOf(priv), Mesh: m, Entitlement: s.entitlement})
}

func (s *Server) deleteAccount(w http.ResponseWriter, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		AccountID string `json:"accountId"`
		By        string `json:"by"`
		TS        uint64 `json:"ts"`
		Proof     string `json:"proof"`
	}
	if !decode(r, &in) || in.AccountID == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad request"})
		return
	}
	by, err1 := ident.DecodeKey(in.By)
	proof, err2 := ident.B64.DecodeString(in.Proof)
	now := s.now()
	skew := now.Sub(time.UnixMilli(int64(in.TS)))
	if err1 != nil || err2 != nil || skew > login.ForgetWindow || skew < -login.ForgetWindow ||
		!ed25519.Verify(by, login.DeleteAccountMessage(in.AccountID, in.TS), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad proof or stale ts"})
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.deletingAccts[in.AccountID] {
		reply(w, http.StatusConflict, map[string]string{"error": "account_deleting", "existingAccountId": in.AccountID})
		return
	}
	e := s.registry[in.AccountID]
	if e == nil || s.deletedAccts[in.AccountID] {
		reply(w, http.StatusNotFound, map[string]string{"error": "not_found"})
		return
	}
	byID := ident.NodeID(by)
	if _, ok := e.nodes[byID]; !ok {
		reply(w, http.StatusForbidden, map[string]string{"error": "forbidden", "message": "signer is not authorized for this account"})
		return
	}
	delete(s.registry, in.AccountID)
	s.deletedAccts[in.AccountID] = true
	select {
	case s.deleted <- in.AccountID:
	default:
	}
	reply(w, http.StatusOK, login.DeleteAccountResponse{Deleted: true, AccountID: in.AccountID})
}

func (s *Server) register(w http.ResponseWriter, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		Assertion *login.Assertion `json:"assertion"`
		MeshID    string           `json:"meshId"`
		Proof     string           `json:"proof"`
	}
	if !decode(r, &in) || in.Assertion == nil || in.MeshID == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad request"})
		return
	}
	signPub, err1 := ident.DecodeKey(in.Assertion.A.SignPub)
	proof, err2 := ident.B64.DecodeString(in.Proof)
	if err1 != nil || err2 != nil || !ed25519.Verify(signPub, login.RegisterMessage(in.Assertion.Body, in.MeshID), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_proof"})
		return
	}
	now := s.now()
	s.mu.Lock()
	defer s.mu.Unlock()
	a := in.Assertion
	ok := false
	for _, k := range s.keys {
		if a.Verify(keyOf(k)) == nil {
			ok = true
		}
	}
	if !ok || a.A.Iss != s.URL {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_signature"})
		return
	}
	if !now.Before(time.Unix(a.A.Exp, 0)) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "expired"})
		return
	}
	if s.resetFor[a.Hash()] {
		reply(w, http.StatusForbidden, map[string]string{"error": "login_intent_required"})
		return
	}
	if s.used[a.Hash()] {
		reply(w, http.StatusConflict, map[string]string{"error": "assertion_used"})
		return
	}
	acctKey := a.A.CanonicalAccountID()
	e := s.registry[acctKey]
	if e == nil {
		e = &entry{meshID: in.MeshID, nodes: map[string]login.OfferedMember{}}
		s.registry[acctKey] = e
	} else if e.meshID != in.MeshID {
		reply(w, http.StatusConflict, map[string]any{"error": "mesh_mismatch", "meshId": e.meshID})
		return
	}
	s.used[a.Hash()] = true
	sp, _ := ident.DecodeKey(a.A.SignPub)
	nodeID := ident.NodeID(sp)
	e.nodes[nodeID] = login.OfferedMember{NodeID: nodeID, SignPub: a.A.SignPub, NoisePub: a.A.NoisePub, Name: s.names[a.Hash()]}
	delete(e.vouchedBy, nodeID)
	resp := map[string]any{"ok": true, "nodeId": nodeID, "meshId": in.MeshID}
	if s.registerEntitlement != "" {
		resp["entitlement"] = s.registerEntitlement
	}
	reply(w, http.StatusOK, resp)
}

func (s *Server) vouch(w http.ResponseWriter, body interface{ Read([]byte) (int, error) }) {
	var in struct {
		AccountID      string `json:"accountId"`
		MeshID         string `json:"meshId"`
		MemberSignPub  string `json:"memberSignPub"`
		MemberNoisePub string `json:"memberNoisePub"`
		Name           string `json:"name"`
		By             string `json:"by"`
		TS             uint64 `json:"ts"`
		Proof          string `json:"proof"`
	}
	if !decode(body, &in) || in.AccountID == "" || in.MeshID == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	by, e1 := ident.DecodeKey(in.By)
	sign, e2 := ident.DecodeKey(in.MemberSignPub)
	noise, e3 := ident.DecodeKey(in.MemberNoisePub)
	proof, e4 := ident.B64.DecodeString(in.Proof)
	skew := s.now().Sub(time.UnixMilli(int64(in.TS)))
	if e1 != nil || e2 != nil || e3 != nil || e4 != nil || skew > login.ForgetWindow || skew < -login.ForgetWindow || !ed25519.Verify(by, login.VouchMessage(in.AccountID, in.MeshID, sign, noise, in.TS), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	byID, nodeID := ident.NodeID(by), ident.NodeID(sign)
	if byID == nodeID {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	if in.Name == "" {
		in.Name = "host-" + nodeID[:6]
	}
	if !ident.ValidName(in.Name) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	e := s.registry[in.AccountID]
	if e == nil || s.deletedAccts[in.AccountID] || s.deletingAccts[in.AccountID] {
		reply(w, http.StatusForbidden, map[string]string{"error": "account_inactive"})
		return
	}
	if entitlement, ok := s.eaAccounts[in.AccountID]; ok && !entitlement.RelayAllowed {
		reply(w, http.StatusForbidden, map[string]string{"error": "voucher_not_eligible"})
		return
	}
	if _, ok := e.nodes[byID]; !ok || e.vouchedBy[byID] != "" {
		reply(w, http.StatusForbidden, map[string]string{"error": "voucher_not_eligible"})
		return
	}
	if e.meshID != in.MeshID {
		reply(w, http.StatusConflict, map[string]string{"error": "mesh_mismatch"})
		return
	}
	if last, ok := s.forgotAt[nodeID]; ok && s.now().Sub(time.UnixMilli(last)) < 40*time.Minute {
		reply(w, http.StatusConflict, map[string]any{"error": "member_forgotten", "retryAfterSec": 2400})
		return
	}
	for account, other := range s.registry {
		if account != in.AccountID {
			if _, exists := other.nodes[nodeID]; exists {
				reply(w, http.StatusForbidden, map[string]string{"error": "node_owned_by_other_account"})
				return
			}
		}
	}
	_, already := e.nodes[nodeID]
	limit, limited := s.maxHosts[in.AccountID]
	if !already && limited && len(e.nodes) >= limit {
		reply(w, http.StatusConflict, map[string]any{"error": "DEVICE_LIMIT_REACHED", "deviceKind": "host", "limit": limit, "activeHosts": len(e.nodes)})
		return
	}
	if !already {
		if e.vouchedBy == nil {
			e.vouchedBy = map[string]string{}
		}
		e.nodes[nodeID] = login.OfferedMember{NodeID: nodeID, SignPub: in.MemberSignPub, NoisePub: in.MemberNoisePub, Name: in.Name}
		e.vouchedBy[nodeID] = byID
	}
	reply(w, http.StatusOK, map[string]any{"ok": true, "nodeId": nodeID, "meshId": e.meshID, "deviceKind": "host", "vouched": true, "alreadyRegistered": already, "activeHosts": len(e.nodes), "maxHosts": limit})
}

func (s *Server) refreshEntitlementHandler(w http.ResponseWriter, r *http.Request, body interface{ Read([]byte) (int, error) }) {
	// Mirror goat-cloud/src/worker.ts:1239: Bearer header must not be used for PoP refresh.
	if strings.TrimSpace(r.Header.Get("Authorization")) != "" {
		reply(w, http.StatusUnauthorized, map[string]string{"error": "unexpected_bearer_on_pop_refresh"})
		return
	}
	var in struct {
		AccountID string `json:"accountId"`
		By        string `json:"by"`
		TS        uint64 `json:"ts"`
		Proof     string `json:"proof"`
	}
	if !decode(body, &in) || in.AccountID == "" {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	by, err1 := ident.DecodeKey(in.By)
	proof, err2 := ident.B64.DecodeString(in.Proof)
	now := s.now()
	skew := now.Sub(time.UnixMilli(int64(in.TS)))
	if err1 != nil || err2 != nil || skew > login.ForgetWindow || skew < -login.ForgetWindow ||
		!ed25519.Verify(by, login.EntitlementRefreshMessage(in.AccountID, in.TS), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_proof_or_stale_ts"})
		return
	}
	byID := ident.NodeID(by)
	s.mu.Lock()
	e := s.registry[in.AccountID]
	registered := e != nil
	if registered {
		_, registered = e.nodes[byID]
	}
	gone, displaced := s.displaced[byID]
	fn := s.refreshEntitlement
	activeHosts := 0
	if e != nil {
		activeHosts = len(e.nodes)
	}
	fallbackTok := s.registerEntitlement
	if fallbackTok == "" {
		fallbackTok = s.entitlement
	}
	s.mu.Unlock()
	if displaced && !registered {
		reply(w, http.StatusForbidden, map[string]any{"error": "fleet_reset_displaced", "displacedAtMs": gone.DisplacedAtMs, "actorNodeName": gone.ActorNodeName})
		return
	}
	if !registered {
		reply(w, http.StatusForbidden, map[string]string{"error": "node_not_registered"})
		return
	}
	tok := fallbackTok
	exp := now.Add(30 * time.Minute).Unix()
	if fn != nil {
		tok, exp = fn(in.AccountID, byID)
	}
	if strings.TrimSpace(tok) == "" {
		reply(w, http.StatusForbidden, map[string]string{"error": "entitlement_unavailable"})
		return
	}
	s.refreshCalls.Add(1)
	reply(w, http.StatusOK, map[string]any{
		"entitlement":  tok,
		"expiresAt":    exp,
		"deviceKind":   "host",
		"relayAllowed": true,
		"allowProxy":   false,
		"activeHosts":  activeHosts,
		"activePhones": 0,
	})
}

func (s *Server) forget(w http.ResponseWriter, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		NodeID string `json:"nodeId"`
		By     string `json:"by"`
		TS     uint64 `json:"ts"`
		Proof  string `json:"proof"`
	}
	if !decode(r, &in) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad request"})
		return
	}
	by, err1 := ident.DecodeKey(in.By)
	proof, err2 := ident.B64.DecodeString(in.Proof)
	now := s.now()
	skew := now.Sub(time.UnixMilli(int64(in.TS)))
	if err1 != nil || err2 != nil || skew > login.ForgetWindow || skew < -login.ForgetWindow ||
		!ed25519.Verify(by, login.ForgetMessage(in.NodeID, in.TS), proof) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad proof or stale ts"})
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	byID := ident.NodeID(by)
	knownSigner := false
	for _, e := range s.registry {
		if _, ok := e.nodes[byID]; ok {
			knownSigner = true
			break
		}
	}
	for _, e := range s.registry {
		if _, ok := e.nodes[in.NodeID]; !ok {
			continue
		}
		if _, ok := e.nodes[byID]; !ok && byID != in.NodeID {
			reply(w, http.StatusForbidden, map[string]string{"error": "signer is not under this account"})
			return
		}
		delete(e.nodes, in.NodeID)
		delete(e.vouchedBy, in.NodeID)
		s.forgotAt[in.NodeID] = now.UnixMilli()
		select {
		case s.forgot <- in.NodeID:
		default:
		}
	}
	if knownSigner {
		s.forgotAt[in.NodeID] = now.UnixMilli()
	}
	reply(w, http.StatusOK, map[string]bool{"ok": true})
}

// SplitAccount parses "sub,email" (the command's --approve flag).
func SplitAccount(s string) (login.Account, bool) {
	sub, rest, ok := strings.Cut(s, ",")
	email, account, _ := strings.Cut(rest, ",")
	return login.Account{Sub: sub, Email: email, AccountID: account}, ok && sub != ""
}

func (s *Server) attempt(code int) {
	select {
	case s.attempts <- code:
	default:
	}
}

// SetNow replaces the service's clock (time.Now by default).
func (s *Server) SetNow(f func() time.Time) { s.clock.Store(&f) }

func (s *Server) now() time.Time {
	if f := s.clock.Load(); f != nil {
		return (*f)()
	}
	return time.Now()
}

// EarlyAccessCode configures one test early-access invite code in logintest.Server.
type EarlyAccessCode struct {
	Code        string
	MaxUses     int
	UsedCount   int
	ExpiresAt   time.Time
	Revoked     bool
	Tier        string
	MaxHosts    *int
	MaxPhones   *int
	AllowProxy  bool
	CapBytes    uint64
	Entitlement string
}

func intPtr(v int) *int { return &v }

func eaTierRank(tier string) int {
	switch strings.ToLower(strings.TrimSpace(tier)) {
	case "free":
		return 1
	case "pro":
		return 2
	case "ultra":
		return 3
	default:
		return 0
	}
}

// AddEarlyAccessCode registers a fake early-access invite code on the test server.
func (s *Server) AddEarlyAccessCode(c EarlyAccessCode) {
	code := login.NormalizeEarlyAccessCode(c.Code)
	cp := c
	cp.Code = code
	if cp.MaxUses <= 0 {
		cp.MaxUses = 1
	}
	if cp.Tier == "" {
		cp.Tier = "free"
	}
	switch strings.ToLower(cp.Tier) {
	case "free":
		if cp.MaxHosts == nil {
			cp.MaxHosts = intPtr(3)
		}
		if cp.MaxPhones == nil {
			cp.MaxPhones = intPtr(2)
		}
		if cp.CapBytes == 0 {
			cp.CapBytes = 200 << 30
		}
	case "pro":
		if cp.MaxHosts == nil {
			cp.MaxHosts = intPtr(15)
		}
		if cp.MaxPhones == nil {
			cp.MaxPhones = intPtr(5)
		}
		if cp.CapBytes == 0 {
			cp.CapBytes = 1000 << 30
		}
	case "ultra":
		if cp.MaxHosts == nil {
			cp.MaxHosts = intPtr(100)
		}
		cp.AllowProxy = false
	}
	s.mu.Lock()
	s.eaCodes[code] = &cp
	s.mu.Unlock()
}

func (s *Server) accountForSignerLocked(byID string) string {
	for acctKey, e := range s.registry {
		if _, ok := e.nodes[byID]; ok {
			return acctKey
		}
	}
	return ""
}

// RegisterBearerToken associates a bearer entitlement token with accountID for early-access endpoints.
func (s *Server) RegisterBearerToken(token, accountID string) {
	s.mu.Lock()
	s.eaTokens[strings.TrimSpace(token)] = strings.TrimSpace(accountID)
	s.mu.Unlock()
}

func extractBearer(r *http.Request) string {
	h := strings.TrimSpace(r.Header.Get("Authorization"))
	if len(h) > 7 && strings.EqualFold(h[:7], "Bearer ") {
		return strings.TrimSpace(h[7:])
	}
	return ""
}

func (s *Server) redeemEarlyAccess(w http.ResponseWriter, req *http.Request, r interface{ Read([]byte) (int, error) }) {
	var in struct {
		Code      string `json:"code"`
		AccountID string `json:"accountId"`
		By        string `json:"by"`
		TS        uint64 `json:"ts"`
		Proof     string `json:"proof"`
	}
	if !decode(r, &in) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "bad_request"})
		return
	}
	normalized := login.NormalizeEarlyAccessCode(in.Code)
	if !login.ValidEarlyAccessCode(normalized) {
		reply(w, http.StatusBadRequest, map[string]string{"error": "invalid_code_format"})
		return
	}
	now := s.now()
	bearer := extractBearer(req)

	s.mu.Lock()
	defer s.mu.Unlock()

	var acctID string
	if bearer != "" {
		acctID = s.eaTokens[bearer]
		if acctID == "" {
			reply(w, http.StatusUnauthorized, map[string]string{"error": "invalid_bearer"})
			return
		}
	} else if in.AccountID != "" && in.By != "" && in.TS != 0 && in.Proof != "" {
		by, err1 := ident.DecodeKey(in.By)
		proof, err2 := ident.B64.DecodeString(in.Proof)
		skew := now.Sub(time.UnixMilli(int64(in.TS)))
		if err1 != nil || err2 != nil || skew > login.ForgetWindow || skew < -login.ForgetWindow ||
			!ed25519.Verify(by, login.RedeemEarlyAccessMessage(in.AccountID, normalized, in.TS), proof) {
			reply(w, http.StatusBadRequest, map[string]string{"error": "bad_proof_or_stale_ts"})
			return
		}
		byID := ident.NodeID(by)
		ownerAcct := s.accountForSignerLocked(byID)
		if ownerAcct == "" || ownerAcct != in.AccountID {
			reply(w, http.StatusForbidden, map[string]string{"error": "forbidden"})
			return
		}
		acctID = ownerAcct
	} else {
		reply(w, http.StatusUnauthorized, map[string]string{"error": "unauthorized"})
		return
	}

	entry := s.eaCodes[normalized]
	if entry == nil {
		reply(w, http.StatusNotFound, map[string]string{"error": "invalid_code"})
		return
	}
	if entry.Revoked {
		reply(w, http.StatusGone, map[string]string{"error": "code_revoked"})
		return
	}
	if !entry.ExpiresAt.IsZero() && now.After(entry.ExpiresAt) {
		reply(w, http.StatusGone, map[string]string{"error": "code_expired"})
		return
	}
	if existing, ok := s.eaAccounts[acctID]; ok && existing.RelayAllowed && eaTierRank(entry.Tier) <= eaTierRank(existing.Tier) {
		reply(w, http.StatusConflict, map[string]string{"error": "already_redeemed", "message": "account already redeemed early access"})
		return
	}
	if entry.UsedCount >= entry.MaxUses {
		reply(w, http.StatusConflict, map[string]string{"error": "code_exhausted", "message": "early-access code usage limit reached"})
		return
	}
	entry.UsedCount++
	ent := entry.Entitlement
	if ent == "" {
		ent = s.entitlement
	}
	if ent != "" {
		s.eaTokens[ent] = acctID
	}
	var capGib *int
	if entry.CapBytes > 0 {
		v := int(entry.CapBytes >> 30)
		capGib = &v
	}
	unmetered := strings.EqualFold(entry.Tier, "ultra")
	rate := 2
	switch strings.ToLower(entry.Tier) {
	case "pro":
		rate = 8
	case "ultra":
		rate = 16
	}
	st := login.EarlyAccessStatus{
		Redeemed:       true,
		AccountID:      acctID,
		RelayAllowed:   true,
		Tier:           entry.Tier,
		CapGibPerMonth: capGib,
		CapBytes:       entry.CapBytes,
		Unmetered:      unmetered,
		MaxHosts:       entry.MaxHosts,
		MaxPhones:      entry.MaxPhones,
		AllowProxy:     false,
		MaxRateMibS:    rate,
		RedeemedAt:     now.UnixMilli(),
		Entitlement:    ent,
	}
	s.eaAccounts[acctID] = st
	// Match goat-cloud POST /v1/early-access/redeem canonical JSON (no "status" field).
	reply(w, http.StatusOK, st)
}

func (s *Server) earlyAccessStatus(w http.ResponseWriter, r *http.Request) {
	bearer := extractBearer(r)
	if bearer == "" {
		reply(w, http.StatusUnauthorized, map[string]string{"error": "missing_bearer"})
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	acctID := s.eaTokens[bearer]
	if acctID == "" {
		reply(w, http.StatusUnauthorized, map[string]string{"error": "invalid_bearer"})
		return
	}
	activeHosts := 0
	if e := s.registry[acctID]; e != nil {
		activeHosts = len(e.nodes)
	}
	if st, ok := s.eaAccounts[acctID]; ok {
		resp := st
		resp.Status = "active"
		resp.Redeemed = false
		resp.Entitlement = ""
		resp.ActiveHosts = &activeHosts
		reply(w, http.StatusOK, resp)
		return
	}
	// Match goat-cloud GET /v1/early-access/status for a signed-in waitlist account:
	// account.status is "active", tier is "waitlist", relayAllowed is false.
	zero := 0
	reply(w, http.StatusOK, login.EarlyAccessStatus{
		AccountID:    acctID,
		Status:       "active",
		Tier:         "waitlist",
		RelayAllowed: false,
		MaxHosts:     &zero,
		MaxPhones:    &zero,
		AllowProxy:   false,
		ActiveHosts:  &activeHosts,
	})
}
