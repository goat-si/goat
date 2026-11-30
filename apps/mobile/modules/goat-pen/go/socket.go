// Package penbridge carries WebSocket messages over a Pen service stream.
package penbridge

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/goat-si/goat/apps/pen/mobile"
)

// maxMessageBytes matches crates/goat2-contracts/src/limits.rs WS_MAX_CLIENT_MESSAGE_BYTES: the most the phone sends.
const maxMessageBytes = 8 * 1024 * 1024

// maxReceiveBytes bounds one host frame. The host caps few of its own frames (a read_page of 500 lines of up to 64 KiB
// each is ~32 MB), so the phone takes what v1's phone socket took, 128 MiB (v1 apps/mobile/modules/goat-websocket/ios/
// GoatWebSocketModule.swift:48 @ 916b5ccc1b2), until the contracts define a host-to-client bound the host enforces.
const maxReceiveBytes = 128 * 1024 * 1024

type streamIO struct {
	stream    *mobile.Stream
	pending   []byte
	closeOnce sync.Once
	closeErr  error
}

func (s *streamIO) Read(p []byte) (int, error) {
	for len(s.pending) == 0 {
		b, err := s.stream.Recv()
		if err != nil {
			if errors.Is(err, io.EOF) {
				return 0, io.EOF
			}
			return 0, err
		}
		s.pending = b
	}
	n := copy(p, s.pending)
	s.pending = s.pending[n:]
	return n, nil
}
func (s *streamIO) Write(p []byte) (int, error) {
	if err := s.stream.Send(p); err != nil {
		return 0, err
	}
	return len(p), nil
}
func (s *streamIO) Close() error {
	s.closeOnce.Do(func() { s.closeErr = s.stream.Close() })
	return s.closeErr
}

type streamConn struct{ io.ReadWriteCloser }

func (*streamConn) LocalAddr() net.Addr              { return dummyAddr("local") }
func (*streamConn) RemoteAddr() net.Addr             { return dummyAddr("remote") }
func (*streamConn) SetDeadline(time.Time) error      { return nil }
func (*streamConn) SetReadDeadline(time.Time) error  { return nil }
func (*streamConn) SetWriteDeadline(time.Time) error { return nil }

type dummyAddr string

func (a dummyAddr) Network() string { return "pen" }
func (a dummyAddr) String() string  { return string(a) }

// Socket is a text-only WebSocket over a Pen stream.
type Socket struct {
	conn      *websocket.Conn
	writeMu   sync.Mutex
	closeOnce sync.Once
	closeErr  error
}

// OpenSocket dials the named service and upgrades its stream to a WebSocket.
func (o *Op) OpenSocket(id *mobile.Identity, node *mobile.Node, service, path string, timeoutMs int) (*Socket, error) {
	if id == nil || node == nil {
		return nil, errors.New("penbridge: identity and node are required")
	}
	if timeoutMs <= 0 {
		timeoutMs = 15000
	}
	v, err := o.run(timeoutMs, func() openResult {
		stream, err := mobile.Dial(id, node, service, timeoutMs)
		if err != nil {
			return openResult{err: classifyOpen(err)}
		}
		conn := &streamIO{stream: stream}
		if !o.attach(conn) {
			return openResult{err: errors.New("cancelled")}
		}
		ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
		defer cancel()
		socket, err := openSocket(ctx, conn, node.NodeID(), path)
		if err != nil {
			return openResult{err: err}
		}
		return openResult{value: socket, close: func() { socket.conn.CloseNow() }}
	})
	if err != nil {
		return nil, err
	}
	return v.(*Socket), nil
}

func openSocket(ctx context.Context, stream io.ReadWriteCloser, host, path string) (*Socket, error) {
	if !strings.HasPrefix(path, "/") || strings.HasPrefix(path, "//") {
		stream.Close()
		return nil, errors.New("penbridge: invalid websocket path")
	}
	u := url.URL{Scheme: "ws", Host: host}
	parsed, err := url.ParseRequestURI(path)
	if err != nil {
		stream.Close()
		return nil, err
	}
	u.Path = parsed.Path
	u.RawPath = parsed.RawPath
	u.RawQuery = parsed.RawQuery
	transport := &http.Transport{DisableKeepAlives: true, DialContext: func(context.Context, string, string) (net.Conn, error) { return &streamConn{stream}, nil }}
	c, _, err := websocket.Dial(ctx, u.String(), &websocket.DialOptions{HTTPClient: &http.Client{Transport: transport}})
	if err != nil {
		stream.Close()
		return nil, fmt.Errorf("penbridge: websocket handshake: %w", err)
	}
	c.SetReadLimit(maxReceiveBytes)
	return &Socket{conn: c}, nil
}

// SendText sends one UTF-8 text message. Concurrent calls are serialized.
func (s *Socket) SendText(text string) error {
	if len(text) > maxMessageBytes {
		return errors.New("penbridge: message exceeds 8 MiB")
	}
	s.writeMu.Lock()
	defer s.writeMu.Unlock()
	return s.conn.Write(context.Background(), websocket.MessageText, []byte(text))
}

// RecvText blocks for the next message. A peer close is reported as closed:<code>:<reason>.
func (s *Socket) RecvText() (string, error) {
	typ, b, err := s.conn.Read(context.Background())
	if err != nil {
		var ce websocket.CloseError
		if errors.As(err, &ce) {
			return "", fmt.Errorf("closed:%d:%s", ce.Code, ce.Reason)
		}
		return "", fmt.Errorf("broken: %w", err)
	}
	if typ != websocket.MessageText {
		_ = s.conn.Close(websocket.StatusUnsupportedData, "text required")
		return "", errors.New("broken: binary websocket message refused")
	}
	return string(b), nil
}

// Close sends a close frame; repeated calls return the original result.
func (s *Socket) Close(code int, reason string) error {
	s.closeOnce.Do(func() { s.closeErr = s.conn.Close(websocket.StatusCode(code), reason) })
	return s.closeErr
}
