package phoneoracle

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/stream"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Responder is the reference Go Pen responder a phone (the Rust transport, or this package's dialer) talks to over
// loopback. It answers client sockets on /v1/client/<node> and /v1/direct/<node> (and /slow/v1/client/<node> after
// 350 ms) by running session.Respond on the socket itself, so a phone reaches it both as a relay URL and as a direct
// candidate.
//
// A service session is admitted by name: "refuse-unlisted" and "refuse-unregistered" are explained refusals (contract
// v1.8 / v1.15), "refuse-unknown" an explained policy_block, "refuse-plain" an unexplained one; any other name is
// admitted. An admitted session on the direct-address stream answers the listener's address
// (pen/internal/directaddrs); any other is spliced to an inner WebSocket that echoes each message, answers the text
// "SEND_Z1:<x>" with the binary "Z1<x>" and the text "CLOSE_CLEAN" with a normal close.
//
// Set InviteSecret before Start to also admit a service-pair join with that invite (any service name, its own PSK),
// spliced to the same echo. Set AccountPhone to answer account phone admissions: one "phone-admit" request gets one
// "queued" reply whose code is the session's pairing code (or a wrong code when the device name is "bad-code").
type Responder struct {
	ID           *ident.Identity
	InviteSecret []byte
	AccountPhone bool
	// ServeError, when set before Start, receives the error that ended serving (never http.ErrServerClosed).
	ServeError func(error)

	ln  net.Listener
	srv *http.Server
}

// NewResponder makes a responder for node identity id.
func NewResponder(id *ident.Identity) *Responder { return &Responder{ID: id} }

// Start listens on a loopback port and serves until Close; it returns the listener's host:port.
func (r *Responder) Start() (string, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return "", err
	}
	mux := http.NewServeMux()
	mux.HandleFunc("/v1/client/", r.handle(0))
	mux.HandleFunc("/v1/direct/", r.handle(0))
	mux.HandleFunc("/slow/v1/client/", r.handle(350*time.Millisecond))
	r.ln, r.srv = ln, &http.Server{Handler: mux}
	go func() {
		if err := r.srv.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) && r.ServeError != nil {
			r.ServeError(err)
		}
	}()
	return ln.Addr().String(), nil
}

// Addr is the listener's host:port ("" before Start).
func (r *Responder) Addr() string {
	if r.ln == nil {
		return ""
	}
	return r.ln.Addr().String()
}

// Close stops serving.
func (r *Responder) Close() error {
	if r.srv == nil {
		return nil
	}
	return r.srv.Close()
}

func (r *Responder) handle(delay time.Duration) http.HandlerFunc {
	return func(w http.ResponseWriter, req *http.Request) {
		if delay > 0 {
			select {
			case <-time.After(delay):
			case <-req.Context().Done():
				return
			}
		}
		ws, err := websocket.Accept(w, req, &websocket.AcceptOptions{InsecureSkipVerify: true})
		if err != nil {
			return
		}
		ws.SetReadLimit(16 << 20)
		defer ws.CloseNow()
		r.Serve(req.Context(), &wsRelayConn{ws: ws})
	}
}

// Serve answers one session on conn and returns when it ends.
func (r *Responder) Serve(ctx context.Context, conn relay.Conn) {
	nodeID := r.ID.NodeID()
	sec, err := session.Respond(ctx, conn, r.ID, nodeID, func(kind byte, _ []byte, p session.Payload) ([]byte, error) {
		switch {
		case kind == session.KindSession:
			return admitService(p)
		case kind == session.KindJoin && len(r.InviteSecret) == 32 && p.Stream == "service-pair" &&
			p.Invite == session.ServiceInviteID(r.InviteSecret):
			return session.ServicePSK(r.InviteSecret, nodeID, r.ID.NoisePub, p.Name)
		case kind == session.KindAccount && r.AccountPhone && p.Stream == AccountPhoneStream:
			return nil, nil
		}
		return nil, errors.New("unexpected kind")
	})
	if err != nil {
		return
	}
	defer sec.Close(wire.CodeNormal)
	switch {
	case sec.Kind == session.KindAccount:
		r.answerAdmit(ctx, sec)
	case sec.Payload.Stream == directaddrs.Stream:
		if record, err := directaddrs.Encode([]string{r.Addr()}); err == nil {
			_ = sec.Send(record)
		}
	default:
		innerClient, innerServer := net.Pipe()
		innerCtx, cancelInner := context.WithCancel(ctx)
		defer cancelInner()
		go serveInnerWS(innerCtx, innerServer)
		_ = stream.Splice(innerCtx, sec, innerClient, innerClient, innerClient.Close)
		_ = innerClient.Close()
	}
}

func admitService(p session.Payload) ([]byte, error) {
	switch p.Name {
	case "refuse-unlisted":
		return nil, &session.Refusal{Reason: "unlisted"}
	case "refuse-unregistered":
		return nil, &session.Refusal{Reason: "unregistered"}
	case "refuse-unknown":
		return nil, &session.Refusal{Reason: "policy_block"}
	case "refuse-plain":
		return nil, errors.New("denied")
	}
	return nil, nil
}

// answerAdmit is the node's side of ExchangeAccountPhoneAdmit, without any approval behind it.
func (r *Responder) answerAdmit(ctx context.Context, sec *session.Secure) {
	raw, err := sec.Recv(ctx)
	if err != nil {
		return
	}
	var req struct {
		T          string          `json:"t"`
		Assertion  json.RawMessage `json:"assertion"`
		DeviceName string          `json:"deviceName"`
		Platform   string          `json:"platform"`
	}
	if json.Unmarshal(raw, &req) != nil || req.T != "phone-admit" || !json.Valid(req.Assertion) ||
		req.DeviceName != sec.Payload.Name || req.Platform == "" {
		return
	}
	code := session.PairCode(session.PairSAS(sec.HandshakeHash))
	if req.DeviceName == "bad-code" {
		code = wrongCode(code)
	}
	reply, err := json.Marshal(map[string]string{
		"t": "queued", "id": "req-oracle", "code": code, "machineName": "oracle",
		"nodeId": r.ID.NodeID(), "noisePub": ident.B64.EncodeToString(r.ID.NoisePub),
		"expiresAt": "2099-01-01T00:00:00Z",
	})
	if err == nil {
		_ = sec.Send(reply)
	}
}

// wrongCode is a 6-digit code that differs from code in its last digit.
func wrongCode(code string) string {
	b := []byte(code)
	if len(b) > 0 {
		b[len(b)-1] = '0' + (b[len(b)-1]-'0'+1)%10
	}
	return string(b)
}

// wsRelayConn adapts a *websocket.Conn to relay.Conn.
type wsRelayConn struct {
	ws        *websocket.Conn
	closeOnce sync.Once
	mu        sync.Mutex
}

func (c *wsRelayConn) Send(p []byte) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	return c.ws.Write(ctx, websocket.MessageBinary, p)
}

func (c *wsRelayConn) Recv(ctx context.Context) ([]byte, error) {
	_, data, err := c.ws.Read(ctx)
	if err != nil {
		var ce websocket.CloseError
		if errors.As(err, &ce) {
			return nil, &relay.CloseError{Code: uint16(ce.Code)}
		}
		return nil, err
	}
	return data, nil
}

func (c *wsRelayConn) Close(code uint16) error {
	var err error
	c.closeOnce.Do(func() {
		err = c.ws.Close(websocket.StatusCode(code), "")
	})
	return err
}

// singleConnListener hands one net.Conn to an http.Server, then blocks until closed.
type singleConnListener struct {
	ch   chan net.Conn
	done chan struct{}
	addr net.Addr
	once sync.Once
}

func newSingleConnListener(conn net.Conn) *singleConnListener {
	l := &singleConnListener{
		ch:   make(chan net.Conn, 1),
		done: make(chan struct{}),
		addr: conn.LocalAddr(),
	}
	l.ch <- conn
	return l
}

func (l *singleConnListener) Accept() (net.Conn, error) {
	select {
	case c := <-l.ch:
		return c, nil
	case <-l.done:
		return nil, net.ErrClosed
	}
}

func (l *singleConnListener) Close() error {
	l.once.Do(func() { close(l.done) })
	return nil
}

func (l *singleConnListener) Addr() net.Addr { return l.addr }

func serveInnerWS(ctx context.Context, conn net.Conn) {
	defer conn.Close()
	lis := newSingleConnListener(conn)
	srv := &http.Server{
		Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{InsecureSkipVerify: true})
			if err != nil {
				return
			}
			ws.SetReadLimit(16 << 20)
			defer ws.CloseNow()
			for {
				mt, data, err := ws.Read(r.Context())
				if err != nil {
					return
				}
				if mt == websocket.MessageText {
					text := string(data)
					if text == "CLOSE_CLEAN" {
						_ = ws.Close(websocket.StatusNormalClosure, "bye")
						return
					}
					if rest, ok := strings.CutPrefix(text, "SEND_Z1:"); ok {
						frame := append([]byte{'Z', '1'}, []byte(rest)...)
						if err := ws.Write(r.Context(), websocket.MessageBinary, frame); err != nil {
							return
						}
						continue
					}
				}
				if err := ws.Write(r.Context(), mt, data); err != nil {
					return
				}
			}
		}),
	}
	go func() {
		<-ctx.Done()
		_ = lis.Close()
		_ = srv.Close()
	}()
	_ = srv.Serve(lis)
}
