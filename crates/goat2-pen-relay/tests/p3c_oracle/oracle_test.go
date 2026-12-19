// P3-C Go oracle: answers the cases crates/goat2-pen-relay/tests/p3c_go_parity.rs writes, with the real relayserver
// package. The Rust test adds this file to pen/internal/relayserver through "go test -overlay", so pen/ is never edited.
// Inputs and outputs are JSON; the test compares the Rust port's answers with these.

package relayserver

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"net/netip"
	"os"
	"sort"
	"strings"
	"sync"
	"testing"
	"time"
)

type p3cCase struct {
	ID          string            `json:"id"`
	Kind        string            `json:"kind"`
	Server      *p3cServer        `json:"server"`
	Token       string            `json:"token"`
	Raw         string            `json:"raw"`
	Kid         string            `json:"kid"`
	Alg         string            `json:"alg"`
	Secret      string            `json:"secret"`
	MaxLifeSecs int64             `json:"maxLifeSecs"`
	Claims      *p3cClaims        `json:"claims"`
	Headers     [][2]string       `json:"headers"`
	Remote      string            `json:"remote"`
	Query       string            `json:"query"`
	Floats      []float64         `json:"floats"`
	Steps       []json.RawMessage `json:"steps"`
}

type p3cServer struct {
	Now          int64        `json:"now"`
	Origin       string       `json:"origin"`
	Admin        string       `json:"admin"`
	Stream       string       `json:"stream"`
	RequireEnt   bool         `json:"requireEnt"`
	Tunnel       bool         `json:"tunnel"`
	Ent          *p3cVerifier `json:"ent"`
	Origins      []string     `json:"origins"`
	BrowserWS    bool         `json:"browserWs"`
	TicketTTL    int64        `json:"ticketTTLSecs"`
	MaxTickets   int          `json:"maxTickets"`
	MaxPerAcct   int          `json:"maxTicketsPerAcct"`
	TicketRate   float64      `json:"ticketRate"`
	TicketBurst  float64      `json:"ticketBurst"`
	MaxRevs      int          `json:"maxRevocations"`
	RevTTL       int64        `json:"revocationTTLSecs"`
	MaxSlots     int          `json:"maxOwnerSlots"`
	Trust        []string     `json:"trust"`
	TrustCF      bool         `json:"trustCF"`
	Meter        Meter        `json:"meter"`
	Quota        Quota        `json:"quota"`
	MaxAccounts  int          `json:"maxAccounts"`
	TrafficNodes []string     `json:"trafficNodes"`
	LineBurst    float64      `json:"lineBurst"`
	LineRate     float64      `json:"lineRate"`
}

type p3cVerifier struct {
	Issuer string `json:"issuer"`
	Aud    string `json:"aud"`
	Room   string `json:"room"`
	Skew   int64  `json:"skewSecs"`
	MaxRev int    `json:"maxRev"`
}

type p3cClaims struct {
	JTI     string `json:"jti"`
	Sub     string `json:"sub"`
	NodeID  string `json:"nodeId"`
	Account string `json:"accountId"`
	Owner   string `json:"owner"`
	IAT     int64  `json:"iat"`
	Exp     int64  `json:"exp"`
	NBF     int64  `json:"nbf"`
}

type p3cStep struct {
	Op         string       `json:"op"`
	Method     string       `json:"method"`
	Target     string       `json:"target"`
	Headers    [][2]string  `json:"headers"`
	Body       string       `json:"body"`
	Remote     string       `json:"remote"`
	Role       string       `json:"role"`
	NodeID     string       `json:"nodeId"`
	Query      string       `json:"query"`
	Token      string       `json:"token"`
	Value      string       `json:"value"`
	At         int64        `json:"at"`
	Until      int64        `json:"until"`
	Secs       int64        `json:"secs"`
	Room       int          `json:"room"`
	Sock       string       `json:"sock"`
	Account    string       `json:"account"`
	Ent        *Entitlement `json:"ent"`
	N          int          `json:"n"`
	Control    bool         `json:"control"`
	ToNode     bool         `json:"toNode"`
	Admitted   bool         `json:"admitted"`
	State      string       `json:"state"`
	To         uint64       `json:"to"`
	From       uint64       `json:"from"`
	Answered   bool         `json:"answered"`
	AdmittedMs int64        `json:"admittedMs"`
	EndedMs    int64        `json:"endedMs"`
	By         string       `json:"by"`
	Code       uint16       `json:"code"`
	Live       []struct {
		Node   string `json:"node"`
		Listed bool   `json:"listed"`
		To     uint64 `json:"to"`
		From   uint64 `json:"from"`
	} `json:"live"`
}

func p3cSeed(b byte) ed25519.PrivateKey {
	return ed25519.NewKeyFromSeed(bytes.Repeat([]byte{b}, 32))
}

type p3cClock struct {
	mu  sync.Mutex
	now time.Time
}

func (c *p3cClock) get() time.Time      { c.mu.Lock(); defer c.mu.Unlock(); return c.now }
func (c *p3cClock) add(d time.Duration) { c.mu.Lock(); c.now = c.now.Add(d); c.mu.Unlock() }

func p3cVerifierOf(v *p3cVerifier, clock *p3cClock) *EntitlementVerifier {
	if v == nil {
		return nil
	}
	return &EntitlementVerifier{
		Keys: map[string]ed25519.PublicKey{
			"k1":    p3cSeed(1).Public().(ed25519.PublicKey),
			"k2":    p3cSeed(2).Public().(ed25519.PublicKey),
			"short": ed25519.PublicKey([]byte{1, 2, 3}),
		},
		Issuer: v.Issuer, ExpectedAudience: v.Aud, ExpectedRoom: v.Room,
		Skew: time.Duration(v.Skew) * time.Second, MaxRevocations: v.MaxRev,
		Now: clock.get,
	}
}

func p3cServerOf(c *p3cServer, buf io.Writer) (*Server, *p3cClock) {
	clock := &p3cClock{now: time.Unix(c.Now, 0)}
	s := New(Limits{})
	s.Now = clock.get
	s.traffic.now = clock.get
	s.PublicOrigin = c.Origin
	s.RevocationAdminToken = c.Admin
	s.RevocationStreamToken = c.Stream
	s.RequireEntitlement = c.RequireEnt
	s.EnableV2Tunnel = c.Tunnel
	s.Entitlements = p3cVerifierOf(c.Ent, clock)
	s.WSTicketAllowedOrigins = c.Origins
	s.RequireBrowserWorkspaceClaim = c.BrowserWS
	s.WSTicketTTL = time.Duration(c.TicketTTL) * time.Second
	s.MaxWSTickets = c.MaxTickets
	s.MaxWSTicketsPerAccount = c.MaxPerAcct
	s.WSTicketRatePerIP = c.TicketRate
	s.WSTicketBurstPerIP = c.TicketBurst
	s.MaxRevocations = c.MaxRevs
	s.RevocationTTL = time.Duration(c.RevTTL) * time.Second
	s.MaxOwnerSlots = c.MaxSlots
	for _, p := range c.Trust {
		s.TrustProxyCIDRs = append(s.TrustProxyCIDRs, netip.MustParsePrefix(p))
	}
	s.TrustCFConnectingIP = c.TrustCF
	s.Meter = c.Meter
	s.Quota = c.Quota
	s.maxAccounts = c.MaxAccounts
	if len(c.TrafficNodes) > 0 {
		s.TrafficNodes = map[string]bool{}
		for _, n := range c.TrafficNodes {
			s.TrafficNodes[n] = true
		}
	}
	s.traffic.burst, s.traffic.rate = c.LineBurst, c.LineRate
	if buf != nil {
		s.TrafficLog = buf
	}
	s.initRevocation()
	s.revStore.epoch = "EPOCH"
	return s, clock
}

func p3cHeaders(h http.Header, pairs [][2]string) {
	for _, p := range pairs {
		h.Add(p[0], p[1])
	}
}

type p3cFlushCancel struct {
	*httptest.ResponseRecorder
	cancel func()
}

func (w p3cFlushCancel) Flush() { w.ResponseRecorder.Flush(); w.cancel() }

var p3cHeaderNames = []string{"Content-Type", "Cache-Control", "X-Content-Type-Options", "Vary",
	"Access-Control-Allow-Origin", "Access-Control-Allow-Methods", "Access-Control-Allow-Headers",
	"Access-Control-Max-Age", "Allow", "Retry-After"}

func p3cHTTP(s *Server, st p3cStep, ticket *string) map[string]any {
	body := st.Body
	req := httptest.NewRequest(st.Method, "http://relay.test"+st.Target, strings.NewReader(body))
	if st.Remote != "" {
		req.RemoteAddr = st.Remote
	}
	p3cHeaders(req.Header, st.Headers)
	rec := httptest.NewRecorder()
	switch st.Op {
	case "push":
		s.handleRevocationPush(rec, req)
	case "claim":
		s.handleOwnerSlotClaim(rec, req)
	case "transfer":
		s.handleOwnerSlotTransfer(rec, req)
	case "get":
		s.handleOwnerSlotGet(rec, req)
	case "ticket":
		s.handleWSTicket(rec, req)
	case "observe":
		s.handleEntitlementObserve(rec, req)
	case "stream":
		ctx, cancel := context.WithCancel(req.Context())
		req = req.WithContext(ctx)
		s.handleRevocationStream(p3cFlushCancel{rec, cancel}, req)
		cancel()
	}
	hs := map[string]string{}
	for _, n := range p3cHeaderNames {
		if v := rec.Header().Values(n); len(v) > 0 {
			hs[strings.ToLower(n)] = strings.Join(v, ",")
		}
	}
	out := rec.Body.String()
	if st.Op == "ticket" && rec.Code == 200 {
		var r struct {
			Ticket string `json:"ticket"`
		}
		_ = json.Unmarshal(rec.Body.Bytes(), &r)
		*ticket = r.Ticket
		out = strings.Replace(out, r.Ticket, "TICKET", 1)
	}
	return map[string]any{"status": rec.Code, "headers": hs, "body": out}
}

func p3cEnt(e *Entitlement) any {
	if e == nil {
		return nil
	}
	b, _ := json.Marshal(e)
	return map[string]any{"json": string(b), "kid": e.KeyID}
}

func p3cRun(c p3cCase) any {
	switch c.Kind {
	case "ent_verify":
		s, _ := p3cServerOf(c.Server, nil)
		ent, err := s.Entitlements.VerifyAt(c.Token, s.Now())
		out := map[string]any{"err": nil, "ent": p3cEnt(ent)}
		if err != nil {
			out["err"] = err.Error()
		} else {
			out["flags"] = []any{ent.CanRelay(), ent.Onboarding(), ent.HasControlScope(), ent.HasUplinkScope(),
				ent.HasClientScope(), ent.HasProxyScope(), ent.HasForbiddenProxyClaim(), ent.IsUnmetered(),
				ent.EffectiveRateBytesPerSec()}
		}
		return out
	case "ent_sign":
		var e Entitlement
		if err := json.Unmarshal([]byte(c.Raw), &e); err != nil {
			return map[string]any{"decode": false}
		}
		tok, err := SignEntitlement(p3cSeed(1), c.Kid, e)
		if err != nil {
			return map[string]any{"decode": true, "err": err.Error()}
		}
		return map[string]any{"decode": true, "token": tok}
	case "jwt_verify":
		var v JWTVerifier
		life := time.Duration(c.MaxLifeSecs) * time.Second
		if c.Alg == "HS256" {
			v = NewHMACJWTVerifierWithMaxLifetime([]byte(c.Secret), life)
		} else {
			v = NewEd25519JWTVerifierWithMaxLifetime(p3cSeed(3).Public().(ed25519.PublicKey), life)
		}
		req := httptest.NewRequest("GET", "http://relay.test/", nil)
		p3cHeaders(req.Header, c.Headers)
		cl, err := v.VerifyRequest(req, time.Unix(c.Server.Now, 0))
		out := map[string]any{"err": nil, "claims": nil}
		if err != nil {
			out["err"] = err.Error()
		}
		if cl != nil {
			ns := func(t time.Time) any {
				if t.IsZero() {
					return nil
				}
				return t.UnixNano()
			}
			out["claims"] = []any{cl.JTI, cl.Subject, cl.NodeID, cl.AccountID, cl.OwnerLineageID, ns(cl.IssuedAt), ns(cl.ExpiresAt), ns(cl.NotBefore)}
		}
		return out
	case "jwt_sign":
		cl := JWTClaims{JTI: c.Claims.JTI, Subject: c.Claims.Sub, NodeID: c.Claims.NodeID, AccountID: c.Claims.Account, OwnerLineageID: c.Claims.Owner}
		if c.Claims.IAT != 0 {
			cl.IssuedAt = time.Unix(c.Claims.IAT, 0)
		}
		if c.Claims.Exp != 0 {
			cl.ExpiresAt = time.Unix(c.Claims.Exp, 0)
		}
		if c.Claims.NBF != 0 {
			cl.NotBefore = time.Unix(c.Claims.NBF, 0)
		}
		var tok string
		var err error
		if c.Alg == "HS256" {
			tok, err = SignHMACJWT([]byte(c.Secret), cl)
		} else {
			tok, err = SignEd25519JWT(p3cSeed(3), cl)
		}
		if err != nil {
			return map[string]any{"err": err.Error()}
		}
		return map[string]any{"token": tok}
	case "control_bearer":
		req := httptest.NewRequest("GET", "http://relay.test/", nil)
		p3cHeaders(req.Header, c.Headers)
		tok, present, err := extractRevocationControlBearerToken(req)
		return []any{tok, present, err != nil}
	case "time":
		var v struct {
			T time.Time `json:"t"`
		}
		if err := json.Unmarshal([]byte(`{"t":`+c.Raw+"}"), &v); err != nil {
			return map[string]any{"ok": false}
		}
		b, err := json.Marshal(v.T.UTC())
		var js any
		if err == nil {
			js = string(b)
		}
		return map[string]any{"ok": true, "zero": v.T.IsZero(), "nanos": v.T.UTC().UnixNano(), "json": js}
	case "float":
		var out []string
		for _, f := range c.Floats {
			b, _ := json.Marshal(f)
			out = append(out, string(b))
		}
		return out
	case "source_key":
		s, _ := p3cServerOf(c.Server, nil)
		req := httptest.NewRequest("GET", "http://relay.test/", nil)
		req.RemoteAddr = c.Remote
		p3cHeaders(req.Header, c.Headers)
		return s.clientSourceKey(req)
	case "subproto":
		req := httptest.NewRequest("GET", "http://relay.test/?"+c.Query, nil)
		p3cHeaders(req.Header, c.Headers)
		pen, tick, reason := parseTunnelSubprotocols(req)
		return []any{pen, tick, reason, hasForbiddenAuthQuery(req)}
	case "steps":
		return p3cSteps(c)
	}
	return nil
}

func p3cSteps(c p3cCase) []any {
	var log bytes.Buffer
	var logMu sync.Mutex
	var w io.Writer
	if len(c.Server.TrafficNodes) > 0 || c.Server.LineBurst > 0 {
		w = p3cLockedWriter{&log, &logMu}
	}
	s, clock := p3cServerOf(c.Server, w)
	rooms := map[int]*room{}
	socks := map[string]*sock{}
	ticket := ""
	var out []any
	for _, raw := range c.Steps {
		var st p3cStep
		if err := json.Unmarshal(raw, &st); err != nil {
			panic(err)
		}
		for i := range st.Headers {
			st.Headers[i][1] = strings.ReplaceAll(strings.ReplaceAll(st.Headers[i][1], "$TICKET", ticket), "$EPOCH", "EPOCH")
		}
		st.Target = strings.ReplaceAll(st.Target, "$EPOCH", "EPOCH")
		rm := rooms[st.Room]
		switch st.Op {
		case "push", "claim", "transfer", "get", "ticket", "observe", "stream":
			out = append(out, p3cHTTP(s, st, &ticket))
		case "advance":
			clock.add(time.Duration(st.Secs) * time.Second)
			out = append(out, nil)
		case "consume", "admit_client":
			req := httptest.NewRequest("GET", "http://relay.test/?"+st.Query, nil)
			p3cHeaders(req.Header, st.Headers)
			var ent *Entitlement
			var code uint16
			var reason string
			pen := false
			if st.Op == "consume" {
				ent, pen, code, reason = s.verifyClientOrTunnelAuth(req, st.Role, st.NodeID)
			} else {
				ent, code, reason = s.verifyClientEntitlement(req)
			}
			out = append(out, []any{p3cEnt(ent), code, reason, pen})
		case "admit_uplink":
			req := httptest.NewRequest("GET", "http://relay.test/", nil)
			p3cHeaders(req.Header, st.Headers)
			ent, status, code, reason := s.verifyUplinkEntitlement(req, st.NodeID)
			out = append(out, []any{p3cEnt(ent), status, code, reason})
		case "revoke":
			var ev RevocationEvent
			_ = json.Unmarshal([]byte(st.Body), &ev)
			kicked, err := s.RevokeJWTWithErr(ev)
			es := ""
			if err != nil {
				es = err.Error()
			}
			out = append(out, []any{kicked, es})
		case "ent_revoke":
			until := time.Time{}
			if st.Until != 0 {
				until = time.Unix(st.Until, 0)
			}
			at := time.Time{}
			if st.At != 0 {
				at = time.Unix(st.At, 0)
			}
			switch st.Role {
			case "jti":
				s.RevokeEntitlement(st.Value, until)
			case "account":
				s.RevokeAccountEntitlementsBefore(st.Value, at, until)
			case "node":
				s.RevokeNodeEntitlementsBefore(st.Value, at, until)
			}
			out = append(out, nil)
		case "verify":
			ent, err := s.verifyEntitlementTokenFor(st.Token, st.Value)
			es := ""
			if err != nil {
				es = err.Error()
			}
			out = append(out, []any{p3cEnt(ent), es})
		case "is_revoked":
			iat := time.Time{}
			if st.At != 0 {
				iat = time.Unix(st.At, 0)
			}
			out = append(out, s.IsJWTRevokedAt(st.Token, st.Account, st.NodeID, iat))
		case "count":
			s.countEntitlement(st.Role, st.Admitted)
			out = append(out, nil)
		case "bind":
			if rm == nil {
				rm = &room{srv: s, nodeID: st.NodeID, accountID: nodeBillingKey(st.NodeID), clients: map[uint32]*sock{}}
				rooms[st.Room] = rm
			}
			s.mu.Lock()
			s.bindRoomAccountLocked(rm, st.Ent)
			s.bindRoomQuotaLocked(rm, st.Ent)
			s.mu.Unlock()
			out = append(out, rm.accountID)
		case "admit":
			ok, code := rm.admit(st.Control)
			out = append(out, []any{ok, code})
		case "fits":
			out = append(out, rm.acct == nil || st.N == 0 || rm.acct.fits(s.traffic.clock(), uint64(st.N), st.Control, s.Meter))
		case "charge":
			k := socks[st.Sock]
			if k == nil {
				k = &sock{control: st.Control}
				socks[st.Sock] = k
			}
			out = append(out, rm.chargeForwarded(k, st.N, st.ToNode))
		case "usage":
			u, ok := s.Usage(st.Account)
			if !ok {
				out = append(out, nil)
			} else {
				out = append(out, []any{u.Month, u.Used, u.ToNode, u.FromNode, u.ControlFree, u.ControlOver})
			}
		case "drop":
			s.dropAccountLocked(rm.accountID, rm, rm.acct)
			rm.acct = nil
			s.releaseQuotaLocked(rm.quota)
			rm.quota = nil
			out = append(out, len(s.accounts))
		case "frame":
			out = append(out, rm.allowQuotaFrame(st.N))
		case "session":
			out = append(out, rm.allowQuotaSession())
		case "qstats":
			q := s.QuotaStats(st.Account)
			out = append(out, []any{q.ByteRejects, q.FrameRejects, q.SessionRejects, s.QuotaAccounts()})
		case "prune":
			s.PruneQuotas()
			out = append(out, s.QuotaAccounts())
		case "write":
			var b bytes.Buffer
			if err := s.WriteMeter(&b); err != nil {
				out = append(out, err.Error())
			} else {
				out = append(out, p3cSortMeter(b.Bytes()))
			}
		case "restore":
			err := s.RestoreMeter([]byte(st.State))
			if err != nil {
				out = append(out, err.Error())
			} else {
				out = append(out, "")
			}
		case "tsession":
			t := &sessionTally{srv: s, node: prefix(st.NodeID), listed: s.TrafficNodes[st.NodeID]}
			t.refs.Store(1)
			t.toNode.Store(st.To)
			t.fromNode.Store(st.From)
			t.answered, t.admitted, t.ended, t.by, t.code = st.Answered, time.UnixMilli(st.AdmittedMs), time.UnixMilli(st.EndedMs), st.By, st.Code
			s.trafficStart()
			t.release()
			out = append(out, nil)
		case "tover":
			s.trafficStart()
			s.traffic.controlOver(st.NodeID, s.TrafficNodes[st.NodeID], s.traffic.clock())
			out = append(out, nil)
		case "summarize":
			s.trafficStart()
			var live []liveBytes
			for _, l := range st.Live {
				live = append(live, liveBytes{node: l.Node, listed: l.Listed, to: l.To, from: l.From})
			}
			s.traffic.summarize(live)
			out = append(out, nil)
		case "tstop":
			s.trafficStop()
			logMu.Lock()
			out = append(out, log.String())
			logMu.Unlock()
		default:
			panic("p3c oracle: unknown op " + st.Op)
		}
	}
	return out
}

type p3cLockedWriter struct {
	b  *bytes.Buffer
	mu *sync.Mutex
}

func (w p3cLockedWriter) Write(p []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.b.Write(p)
}

// p3cSortMeter orders WriteMeter's accounts by id (Go writes them in map order).
func p3cSortMeter(b []byte) string {
	var st struct {
		V        int               `json:"v"`
		Accounts []json.RawMessage `json:"accounts"`
	}
	if err := json.Unmarshal(b, &st); err != nil {
		return "unparsable: " + string(b)
	}
	sort.Slice(st.Accounts, func(i, j int) bool { return string(st.Accounts[i]) < string(st.Accounts[j]) })
	parts := make([]string, len(st.Accounts))
	for i, a := range st.Accounts {
		parts[i] = string(a)
	}
	return fmt.Sprintf("{\"v\":%d,\"accounts\":[%s]}\n", st.V, strings.Join(parts, ","))
}

func TestP3COracle(t *testing.T) {
	in := os.Getenv("P3C_CASES")
	if in == "" {
		t.Skip("P3C_CASES not set")
	}
	b, err := os.ReadFile(in)
	if err != nil {
		t.Fatal(err)
	}
	var cases []p3cCase
	if err := json.Unmarshal(b, &cases); err != nil {
		t.Fatal(err)
	}
	out := map[string]any{}
	for _, c := range cases {
		out[c.ID] = p3cRun(c)
	}
	res, err := json.Marshal(out)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(os.Getenv("P3C_OUT"), res, 0o600); err != nil {
		t.Fatal(err)
	}
}
