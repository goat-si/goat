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

// maxReceiveBytes matches crates/goat2-contracts/src/limits.rs HOST_FRAME_MAX_BYTES (8 MiB, C5-28):
// the host enforces this upper bound on every serialized host-to-client frame, and JS wire.ts
// rejects anything larger immediately, so capping here prevents unbounded Go allocations.
const maxReceiveBytes = 8 * 1024 * 1024

// defaultWriteTimeout bounds any single WebSocket write so a stalled cellular link fails cleanly instead of freezing
// socket ops forever.
const defaultWriteTimeout = 15 * time.Second

// writeQueueSize bounds pending FIFO text writes waiting for the socket's write worker.
const writeQueueSize = 64

var (
	errWriteTimeout = errors.New("penbridge: write timeout")
	errSocketClosed = errors.New("penbridge: socket closed")
)

type writeReq struct {
	text string
	res  chan error
}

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

type streamConn struct {
	io.ReadWriteCloser
	mu      sync.Mutex
	readErr error
}

func (c *streamConn) Read(p []byte) (int, error) {
	n, err := c.ReadWriteCloser.Read(p)
	if err != nil && mobile.RelayCloseCode(err) != 0 {
		c.mu.Lock()
		if c.readErr == nil {
			c.readErr = err
		}
		c.mu.Unlock()
	}
	return n, err
}

func (c *streamConn) relayCloseError() (int, error) {
	c.mu.Lock()
	err := c.readErr
	c.mu.Unlock()
	if err == nil {
		return 0, nil
	}
	return mobile.RelayCloseCode(err), err
}

func (*streamConn) LocalAddr() net.Addr              { return dummyAddr("local") }
func (*streamConn) RemoteAddr() net.Addr             { return dummyAddr("remote") }
func (*streamConn) SetDeadline(time.Time) error      { return nil }
func (*streamConn) SetReadDeadline(time.Time) error  { return nil }
func (*streamConn) SetWriteDeadline(time.Time) error { return nil }

type dummyAddr string

func (a dummyAddr) Network() string { return "pen" }
func (a dummyAddr) String() string  { return string(a) }

type relaySocketCloseError struct {
	code   int
	reason string
	cause  error
}

func (e *relaySocketCloseError) Error() string  { return fmt.Sprintf("closed:%d:%s", e.code, e.reason) }
func (e *relaySocketCloseError) Unwrap() error  { return e.cause }
func (e *relaySocketCloseError) CloseCode() int { return e.code }

func formatRelaySocketClose(code int, cause error) error {
	reason := ""
	if code == mobile.RelayCloseCodeOverCap {
		reason = mobile.OverCapErrorCode
	} else if cause != nil {
		reason = cause.Error()
	}
	return &relaySocketCloseError{code: code, reason: reason, cause: cause}
}

// Socket is a text-only WebSocket over a Pen stream.
type Socket struct {
	conn            *websocket.Conn
	stream          io.ReadWriteCloser
	streamCloseCode func() (int, error)
	writeTimeout    time.Duration

	writeCtx    context.Context
	writeCancel context.CancelFunc
	writes      chan writeReq
	writerDone  chan struct{}

	writeStateMu sync.Mutex
	writeErr     error

	localCloseMu     sync.Mutex
	localClosed      bool
	localCloseCode   int
	localCloseReason string

	closeOnce sync.Once
	closeErr  error

	// path is the winning path kind of the Pen session under the socket (path.go).
	path socketPath

	// done closes when the socket closes (Close or closeNow); the fail-back monitor ends with it (failback.go).
	done     chan struct{}
	doneOnce sync.Once
}

func (s *Socket) markDone() { s.doneOnce.Do(func() { close(s.done) }) }

func (s *Socket) localClose() (bool, int, string) {
	s.localCloseMu.Lock()
	defer s.localCloseMu.Unlock()
	return s.localClosed, s.localCloseCode, s.localCloseReason
}

func newSocket(c *websocket.Conn, stream io.ReadWriteCloser, streamCloseCode func() (int, error), writeTimeout time.Duration) *Socket {
	if writeTimeout <= 0 {
		writeTimeout = defaultWriteTimeout
	}
	ctx, cancel := context.WithCancel(context.Background())
	s := &Socket{
		conn:            c,
		stream:          stream,
		streamCloseCode: streamCloseCode,
		writeTimeout:    writeTimeout,
		writeCtx:        ctx,
		writeCancel:     cancel,
		writes:          make(chan writeReq, writeQueueSize),
		writerDone:      make(chan struct{}),
		done:            make(chan struct{}),
	}
	go s.writeLoop()
	return s
}

func (s *Socket) abortWrites(err error) {
	if err == nil {
		err = errSocketClosed
	}
	s.writeStateMu.Lock()
	if s.writeErr == nil {
		s.writeErr = err
	}
	s.writeStateMu.Unlock()
	s.writeCancel()
}

func (s *Socket) terminalWriteErr() error {
	s.writeStateMu.Lock()
	defer s.writeStateMu.Unlock()
	if s.writeErr != nil {
		return s.writeErr
	}
	return errSocketClosed
}

func (s *Socket) writeOne(text string) error {
	ctx, cancel := context.WithTimeout(s.writeCtx, s.writeTimeout)
	defer cancel()
	err := s.conn.Write(ctx, websocket.MessageText, []byte(text))
	if err != nil && errors.Is(err, context.DeadlineExceeded) {
		return fmt.Errorf("%w: %w", errWriteTimeout, err)
	}
	return err
}

func (s *Socket) drainWrites(err error) {
	for {
		select {
		case req := <-s.writes:
			req.res <- err
		default:
			return
		}
	}
}

func (s *Socket) writeLoop() {
	defer close(s.writerDone)
	for {
		select {
		case <-s.writeCtx.Done():
			s.drainWrites(s.terminalWriteErr())
			return
		case req := <-s.writes:
			err := s.writeOne(req.text)
			req.res <- err
			if err != nil {
				s.abortWrites(err)
				_ = s.conn.CloseNow()
				s.drainWrites(err)
				return
			}
		}
	}
}

func (s *Socket) closeNow() {
	s.markDone()
	s.abortWrites(errSocketClosed)
	_ = s.conn.CloseNow()
	<-s.writerDone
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
		tunnelPool.closeIdleForNode(id, node)
		stream, err := dial(id, node, service, timeoutMs)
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
		socket.setPath(stream.Path())
		socket.watchPrimary(node, stream.Path())
		return openResult{value: socket, close: func() { socket.closeNow() }}
	})
	if err != nil {
		return nil, err
	}
	return v.(*Socket), nil
}

func openSocket(ctx context.Context, stream io.ReadWriteCloser, host, path string) (*Socket, error) {
	return openSocketWithTimeout(ctx, stream, host, path, defaultWriteTimeout)
}

func openSocketWithTimeout(ctx context.Context, stream io.ReadWriteCloser, host, path string, writeTimeout time.Duration) (*Socket, error) {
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
	sc := &streamConn{ReadWriteCloser: stream}
	transport := &http.Transport{DisableKeepAlives: true, DialContext: func(context.Context, string, string) (net.Conn, error) { return sc, nil }}
	c, _, err := websocket.Dial(ctx, u.String(), &websocket.DialOptions{HTTPClient: &http.Client{Transport: transport}})
	if err != nil {
		stream.Close()
		return nil, fmt.Errorf("penbridge: websocket handshake: %w", err)
	}
	c.SetReadLimit(maxReceiveBytes)
	return newSocket(c, stream, sc.relayCloseError, writeTimeout), nil
}

func (s *Socket) enqueueWrite(text string) (<-chan error, error) {
	if len(text) > maxMessageBytes {
		return nil, errors.New("penbridge: message exceeds 8 MiB")
	}
	select {
	case <-s.writeCtx.Done():
		return nil, s.terminalWriteErr()
	default:
	}
	req := writeReq{text: text, res: make(chan error, 1)}
	timer := time.NewTimer(s.writeTimeout)
	defer timer.Stop()
	select {
	case <-s.writeCtx.Done():
		return nil, s.terminalWriteErr()
	case s.writes <- req:
		return req.res, nil
	case <-timer.C:
		err := fmt.Errorf("%w: write queue stalled", errWriteTimeout)
		s.abortWrites(err)
		_ = s.conn.CloseNow()
		return nil, err
	}
}

// SendText sends one UTF-8 text message via the socket's bounded FIFO write worker with a bounded write deadline.
func (s *Socket) SendText(text string) error {
	res, err := s.enqueueWrite(text)
	if err != nil {
		return err
	}
	select {
	case err := <-res:
		return err
	case <-s.writerDone:
		select {
		case err := <-res:
			return err
		default:
			return s.terminalWriteErr()
		}
	}
}

// RecvText blocks for the next message. A peer or relay close is reported as closed:<code>:<reason>.
func (s *Socket) RecvText() (string, error) {
	typ, b, err := s.conn.Read(context.Background())
	if err != nil {
		s.abortWrites(err)
		<-s.writerDone
		var ce websocket.CloseError
		if errors.As(err, &ce) {
			return "", fmt.Errorf("closed:%d:%s", ce.Code, ce.Reason)
		}
		if mobile.IsOverCap(err) {
			return "", formatRelaySocketClose(mobile.RelayCloseCodeOverCap, err)
		}
		if code := mobile.RelayCloseCode(err); code != 0 {
			return "", formatRelaySocketClose(code, err)
		}
		if s.streamCloseCode != nil {
			if code, cause := s.streamCloseCode(); code != 0 {
				return "", formatRelaySocketClose(code, cause)
			}
		}
		if closed, code, reason := s.localClose(); closed {
			return "", fmt.Errorf("closed:%d:%s", code, reason)
		}
		return "", fmt.Errorf("broken: %w", err)
	}
	if typ != websocket.MessageText {
		s.abortWrites(errSocketClosed)
		<-s.writerDone
		_ = s.conn.Close(websocket.StatusUnsupportedData, "text required")
		return "", errors.New("broken: binary websocket message refused")
	}
	return string(b), nil
}

const closeHandshakeTimeout = 250 * time.Millisecond

func isWireCloseCode(code int) bool {
	if code < 1000 || code > 4999 {
		return false
	}
	return code != 1005 && code != 1006 && code != 1015
}

// Close records the caller's close code/reason so RecvText reports a clean local close instead
// of 1006, sends a best-effort WebSocket close frame bounded by closeHandshakeTimeout so healthy
// peers log an accurate close code, and falls back to CloseNow() + stream.Close() so stalled
// peers (e.g. a full 512 KiB Pen stream window) never hang teardown.
func (s *Socket) Close(code int, reason string) error {
	s.closeOnce.Do(func() {
		s.markDone()
		s.localCloseMu.Lock()
		s.localClosed = true
		s.localCloseCode = code
		s.localCloseReason = reason
		s.localCloseMu.Unlock()
		s.abortWrites(errSocketClosed)
		<-s.writerDone
		var err error
		if isWireCloseCode(code) {
			done := make(chan error, 1)
			go func() {
				done <- s.conn.Close(websocket.StatusCode(code), reason)
			}()
			select {
			case err = <-done:
				if err != nil {
					_ = s.conn.CloseNow()
				}
			case <-time.After(closeHandshakeTimeout):
				err = s.conn.CloseNow()
				if s.stream != nil {
					_ = s.stream.Close()
				}
				<-done
			}
		} else {
			err = s.conn.CloseNow()
		}
		if s.stream != nil {
			_ = s.stream.Close()
		}
		if errors.Is(err, net.ErrClosed) || errors.Is(err, io.ErrClosedPipe) {
			err = nil
		}
		s.closeErr = err
	})
	return s.closeErr
}
