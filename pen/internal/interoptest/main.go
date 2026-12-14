// Command interopharness runs a real Go Pen responder on loopback for cross-language
// Rust-initiator <-> Go-responder interoperability tests.
package main

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"

	"github.com/goat-si/goat/apps/pen/internal/directaddrs"
	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
	"github.com/goat-si/goat/apps/pen/internal/state"
	"github.com/goat-si/goat/apps/pen/internal/stream"
)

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
			ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{
				InsecureSkipVerify: true,
			})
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

func main() {
	channelFlag := flag.String("channel", "release", "pen channel (release or dev)")
	pqFlag := flag.String("pq", "prefer", "PQ mode (prefer, require, off)")
	flag.Parse()

	if *channelFlag == "dev" {
		state.Channel = "dev"
	} else {
		state.Channel = ""
	}
	if err := session.ConfigurePQ(*pqFlag); err != nil {
		fmt.Fprintf(os.Stderr, "configure pq: %v\n", err)
		os.Exit(2)
	}

	id, err := ident.Generate(rand.Reader)
	if err != nil {
		fmt.Fprintf(os.Stderr, "generate identity: %v\n", err)
		os.Exit(2)
	}
	nodeID := id.NodeID()

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		fmt.Fprintf(os.Stderr, "listen: %v\n", err)
		os.Exit(2)
	}
	defer ln.Close()

	mux := http.NewServeMux()
	handleOuter := func(delay time.Duration) http.HandlerFunc {
		return func(w http.ResponseWriter, r *http.Request) {
			if delay > 0 {
				select {
				case <-time.After(delay):
				case <-r.Context().Done():
					return
				}
			}
			ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{
				InsecureSkipVerify: true,
			})
			if err != nil {
				return
			}
			ws.SetReadLimit(16 << 20)
			defer ws.CloseNow()

			outer := &wsRelayConn{ws: ws}
			var wantsAddresses bool
			sec, err := session.Respond(r.Context(), outer, id, nodeID, func(kind byte, _ []byte, p session.Payload) ([]byte, error) {
				if kind != session.KindSession {
					return nil, errors.New("unexpected kind")
				}
				wantsAddresses = p.Stream == directaddrs.Stream
				switch p.Name {
				case "echo":
					return nil, nil
				case "refuse-unlisted":
					return nil, &session.Refusal{Reason: "unlisted"}
				case "refuse-unregistered":
					return nil, &session.Refusal{Reason: "unregistered"}
				case "refuse-unknown":
					return nil, &session.Refusal{Reason: "policy_block"}
				case "refuse-plain":
					return nil, errors.New("denied")
				default:
					return nil, nil
				}
			})
			if err != nil {
				return
			}
			defer sec.Close(1000)
			if wantsAddresses {
				record, err := directaddrs.Encode([]string{ln.Addr().String()})
				if err == nil {
					_ = sec.Send(record)
				}
				return
			}

			innerClient, innerServer := net.Pipe()
			innerCtx, cancelInner := context.WithCancel(r.Context())
			defer cancelInner()
			go serveInnerWS(innerCtx, innerServer)

			_ = stream.Splice(innerCtx, sec, innerClient, innerClient, func() error {
				return innerClient.Close()
			})
			_ = innerClient.Close()
		}
	}

	mux.HandleFunc("/v1/client/", handleOuter(0))
	mux.HandleFunc("/v1/direct/", handleOuter(0))
	mux.HandleFunc("/slow/v1/client/", handleOuter(350*time.Millisecond))

	srv := &http.Server{Handler: mux}
	go func() {
		if err := srv.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
			fmt.Fprintf(os.Stderr, "serve: %v\n", err)
		}
	}()

	noisePub := base64.RawURLEncoding.EncodeToString(id.NoisePub)
	signPub := base64.RawURLEncoding.EncodeToString(id.SignPub)
	fmt.Printf("READY %s %s %s %s\n", ln.Addr().String(), nodeID, noisePub, signPub)
	_ = os.Stdout.Sync()

	// Stay alive until stdin closes (parent exit cleanly stops us).
	_, _ = io.Copy(io.Discard, os.Stdin)
	_ = srv.Close()
}
