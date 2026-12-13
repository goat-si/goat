// Package penbridge carries WebSocket messages over a Pen service stream.
package penbridge

import (
	"context"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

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
	text   string
	binary bool
	res    chan error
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

// Socket is a WebSocket over a Pen stream.
type Socket struct {
	speech          bool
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

	// SchemaBinary state (Part 9 P9-1): off until EnableSchemaBinary accepts the host's grant.
	binaryMu        sync.Mutex
	binaryEnabled   bool
	offeredReqID    string
	s2Expected      uint32
	s2UnackedFrames uint32
	s2UnackedBytes  int
}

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

func (s *Socket) writeOne(req writeReq) error {
	ctx, cancel := context.WithTimeout(s.writeCtx, s.writeTimeout)
	defer cancel()
	typ := websocket.MessageText
	if req.binary {
		typ = websocket.MessageBinary
	}
	err := s.conn.Write(ctx, typ, []byte(req.text))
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
			err := s.writeOne(req)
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
		attempt := mobile.NewDialAttempt(nil)
		defer attempt.Close()
		o.mu.Lock()
		if o.reason != nil {
			o.mu.Unlock()
			return openResult{err: errors.New("cancelled")}
		}
		o.cancelDial = func() { _ = attempt.Close() }
		o.mu.Unlock()
		tunnelPool.closeIdleForNode(id, node)
		var conn *streamIO
		stream, err := observedDial(id, node, func() (*mobile.Stream, error) {
			s, err := attempt.Dial(id, node, service, timeoutMs)
			if err != nil {
				return nil, err
			}
			conn = &streamIO{stream: s}
			if !o.attach(conn) {
				return nil, errors.New("cancelled")
			}
			return s, nil
		})
		if err != nil {
			return openResult{err: classifyOpen(err)}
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
	socket := newSocket(c, stream, sc.relayCloseError, writeTimeout)
	socket.speech = strings.HasPrefix(parsed.Path, "/ws/speech/")
	return socket, nil
}

func (s *Socket) enqueueWrite(text string) (<-chan error, error) {
	return s.enqueueMessage(text, false)
}

func (s *Socket) enqueueMessage(text string, binary bool) (<-chan error, error) {
	if len(text) > maxMessageBytes {
		return nil, errors.New("penbridge: message exceeds 8 MiB")
	}
	select {
	case <-s.writeCtx.Done():
		return nil, s.terminalWriteErr()
	default:
	}
	req := writeReq{text: text, binary: binary, res: make(chan error, 1)}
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
	return s.awaitWrite(res)
}

// SendSpeech sends an unframed PCM16 chunk only on the paired speech routes.
// Binary frames on the machine protocol still require a negotiated schema.
func (s *Socket) SendSpeech(encoded string) error {
	const maxPCM = 16 * 1024
	if !s.speech || len(encoded) == 0 || len(encoded) > base64.StdEncoding.EncodedLen(maxPCM) {
		return errors.New("penbridge: invalid speech frame")
	}
	pcm, err := base64.StdEncoding.DecodeString(encoded)
	if err != nil || len(pcm) == 0 || len(pcm) > maxPCM || len(pcm)%2 != 0 {
		return errors.New("penbridge: invalid PCM16")
	}
	result, err := s.enqueueMessage(string(pcm), true)
	if err != nil {
		return err
	}
	return s.awaitWrite(result)
}

func (s *Socket) awaitWrite(res <-chan error) error {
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
// A binary message is a SchemaBinary frame: without an accepted grant it closes the socket with 1003;
// with one its JSON text is returned like a text message and S2 frames are acknowledged.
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
	if typ == websocket.MessageText {
		s.observeGrant(b)
		return string(b), nil
	}
	if !s.schemaBinaryEnabled() {
		s.refuse(websocket.StatusUnsupportedData, "text required")
		return "", errors.New("broken: binary websocket message refused")
	}
	text, ack, err := s.acceptSchemaBinary(b)
	if err != nil {
		var sbErr *schemaBinaryError
		code, reason := websocket.StatusProtocolError, err.Error()
		if errors.As(err, &sbErr) {
			code, reason = sbErr.code, sbErr.reason
		}
		s.refuse(code, reason)
		return "", fmt.Errorf("broken: schema-binary frame refused: %s", reason)
	}
	if ack != nil {
		// Queued behind earlier writes; a failed write aborts the socket and the next read reports it.
		if _, err := s.enqueueMessage(string(ack), true); err != nil {
			return "", err
		}
	}
	return text, nil
}

func (s *Socket) refuse(code websocket.StatusCode, reason string) {
	s.abortWrites(errSocketClosed)
	<-s.writerDone
	_ = s.conn.Close(code, reason)
}

// SchemaBinary v1 (Part 9 P9-1): a 20-byte big-endian header (magic GSB1, version 1, flags, stream,
// reserved, sequence, decoded length, wire length) and the UTF-8 JSON text of one frame. This bridge
// has no zstd decoder, so it never offers codec/zstd-v1 and refuses compressed frames.
const (
	schemaBinaryHeaderLen  = 20
	schemaBinaryMaxDecoded = 8 * 1024 * 1024
	// A whole frame is one WebSocket message, at most maxMessageBytes: the wire payload gets the rest.
	schemaBinaryMaxWire = maxMessageBytes - schemaBinaryHeaderLen
	sbFlagZstd          = 0x01
	sbFlagAck           = 0x02
	sbFlagIdempotent    = 0x04
	sbStreamControl     = 0
	sbStreamVT          = 2
	creditWindowBytes   = 256 * 1024
	ackWindowFrames     = 4
	maxVTFrameBytes     = creditWindowBytes / 2

	capQuic         = "transport/quic-v1"
	capSchemaBinary = "codec/schema-binary-v1"
	capCreditWindow = "flow/credit-window-v1"
	capZstd         = "codec/zstd-v1"
)

var schemaBinaryMagic = [4]byte{'G', 'S', 'B', '1'}

type schemaBinaryError struct {
	code   websocket.StatusCode
	reason string
}

func (e *schemaBinaryError) Error() string { return e.reason }

func sbRefused(code websocket.StatusCode, reason string) error {
	return &schemaBinaryError{code: code, reason: reason}
}

type schemaBinaryFrame struct {
	flags   byte
	stream  byte
	seq     uint32
	payload []byte
}

// decodeSchemaBinary checks the whole header, including the 8 MiB cap, before it touches the payload.
func decodeSchemaBinary(b []byte) (schemaBinaryFrame, error) {
	if len(b) < schemaBinaryHeaderLen {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusProtocolError, "truncated frame")
	}
	if [4]byte(b[0:4]) != schemaBinaryMagic || b[4] != 1 {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusProtocolError, "bad magic or version")
	}
	flags, stream := b[5], b[6]
	if flags&^(sbFlagZstd|sbFlagAck|sbFlagIdempotent) != 0 || stream > sbStreamVT || b[7] != 0 {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusProtocolError, "unknown flags or stream")
	}
	seq := binary.BigEndian.Uint32(b[8:12])
	decoded := binary.BigEndian.Uint32(b[12:16])
	wire := binary.BigEndian.Uint32(b[16:20])
	if decoded > schemaBinaryMaxDecoded || wire > schemaBinaryMaxWire {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusMessageTooBig, "frame over the 8 MiB cap")
	}
	if int(wire) != len(b)-schemaBinaryHeaderLen {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusProtocolError, "wire length mismatch")
	}
	if flags&sbFlagZstd != 0 {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusUnsupportedData, "zstd was not negotiated")
	}
	if flags&sbFlagAck != 0 {
		if flags != sbFlagAck || decoded != 0 || wire != 0 {
			return schemaBinaryFrame{}, sbRefused(websocket.StatusProtocolError, "malformed acknowledgement")
		}
	} else if decoded != wire {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusProtocolError, "length mismatch")
	} else if !utf8.Valid(b[schemaBinaryHeaderLen:]) {
		return schemaBinaryFrame{}, sbRefused(websocket.StatusInvalidFramePayloadData, "payload is not UTF-8")
	}
	return schemaBinaryFrame{flags: flags, stream: stream, seq: seq, payload: b[schemaBinaryHeaderLen:]}, nil
}

func encodeSchemaBinary(stream, flags byte, seq uint32, payload []byte) []byte {
	out := make([]byte, schemaBinaryHeaderLen, schemaBinaryHeaderLen+len(payload))
	copy(out[0:4], schemaBinaryMagic[:])
	out[4], out[5], out[6] = 1, flags, stream
	binary.BigEndian.PutUint32(out[8:12], seq)
	binary.BigEndian.PutUint32(out[12:16], uint32(len(payload)))
	binary.BigEndian.PutUint32(out[16:20], uint32(len(payload)))
	return append(out, payload...)
}

// SchemaBinaryOffer is the comma-separated offer this bridge can honour: the codec and the credit
// window, no zstd (no decoder) and no QUIC (no listener yet).
func SchemaBinaryOffer() string { return capSchemaBinary + "," + capCreditWindow }

// OfferSchemaBinary sends the transport_negotiate offer. The host's transport_negotiated answer is
// applied by RecvText before it returns that answer, so binary is on before the next frame is read
// (the host may send S2 frames right after its grant).
func (s *Socket) OfferSchemaBinary(reqID string) error {
	if reqID == "" || len(reqID) > 128 {
		return errors.New("penbridge: offer needs a request id of at most 128 bytes")
	}
	frame, err := json.Marshal(map[string]any{
		"type":  "transport_negotiate",
		"reqId": reqID,
		"offer": strings.Split(SchemaBinaryOffer(), ","),
	})
	if err != nil {
		return err
	}
	s.binaryMu.Lock()
	if s.binaryEnabled || s.offeredReqID != "" {
		s.binaryMu.Unlock()
		return errors.New("penbridge: schema-binary already offered")
	}
	s.offeredReqID = reqID
	s.binaryMu.Unlock()
	return s.SendText(string(frame))
}

// observeGrant applies the answer to this socket's offer. A refused or malformed grant keeps the
// socket on text.
func (s *Socket) observeGrant(b []byte) {
	s.binaryMu.Lock()
	reqID := s.offeredReqID
	s.binaryMu.Unlock()
	if reqID == "" || !strings.Contains(string(b), "transport_negotiated") {
		return
	}
	var reply struct {
		Type    string   `json:"type"`
		ReqID   string   `json:"reqId"`
		Granted []string `json:"granted"`
		Error   *string  `json:"error"`
	}
	if json.Unmarshal(b, &reply) != nil || reply.Type != "transport_negotiated" || reply.ReqID != reqID {
		return
	}
	s.binaryMu.Lock()
	s.offeredReqID = ""
	s.binaryMu.Unlock()
	if reply.Error == nil {
		_ = s.EnableSchemaBinary(strings.Join(reply.Granted, ","))
	}
}

// EnableSchemaBinary takes the host's comma-separated grant. A grant beyond the offer or with only
// one of codec and credit window is refused; an empty grant keeps the socket text-only.
func (s *Socket) EnableSchemaBinary(granted string) error {
	set := map[string]bool{}
	for _, token := range strings.Split(granted, ",") {
		if token = strings.TrimSpace(token); token != "" {
			set[token] = true
		}
	}
	if set[capZstd] || set[capQuic] {
		return errors.New("penbridge: grant names a capability that was not offered")
	}
	if set[capSchemaBinary] != set[capCreditWindow] {
		return errors.New("penbridge: schema-binary and credit-window come together")
	}
	s.binaryMu.Lock()
	defer s.binaryMu.Unlock()
	if s.binaryEnabled {
		return errors.New("penbridge: schema-binary already enabled")
	}
	s.binaryEnabled = set[capSchemaBinary]
	return nil
}

func (s *Socket) schemaBinaryEnabled() bool {
	s.binaryMu.Lock()
	defer s.binaryMu.Unlock()
	return s.binaryEnabled
}

// acceptSchemaBinary decodes one frame and, for S2, returns the acknowledgement when one is due
// (every ackWindowFrames frames or half the credit window).
func (s *Socket) acceptSchemaBinary(b []byte) (string, []byte, error) {
	frame, err := decodeSchemaBinary(b)
	if err != nil {
		return "", nil, err
	}
	if frame.flags&sbFlagAck != 0 {
		// This bridge sends no S2 frames, so the host has nothing to acknowledge.
		return "", nil, sbRefused(websocket.StatusProtocolError, "unexpected acknowledgement")
	}
	var ack []byte
	if frame.stream == sbStreamVT {
		s.binaryMu.Lock()
		if frame.seq != s.s2Expected || len(frame.payload) > maxVTFrameBytes {
			s.binaryMu.Unlock()
			return "", nil, sbRefused(websocket.StatusProtocolError, "S2 frame out of order or too large")
		}
		s.s2Expected++
		s.s2UnackedFrames++
		s.s2UnackedBytes += len(frame.payload)
		if s.s2UnackedFrames >= ackWindowFrames || s.s2UnackedBytes >= creditWindowBytes/2 {
			s.s2UnackedFrames, s.s2UnackedBytes = 0, 0
			ack = encodeSchemaBinary(sbStreamVT, sbFlagAck, frame.seq, nil)
		}
		s.binaryMu.Unlock()
	}
	return string(frame.payload), ack, nil
}

// SendSchemaBinary sends one frame's JSON text as an S0 SchemaBinary frame; refused before a grant.
func (s *Socket) SendSchemaBinary(text string) error {
	if !s.schemaBinaryEnabled() {
		return errors.New("penbridge: schema-binary not negotiated")
	}
	if !utf8.ValidString(text) || len(text) > schemaBinaryMaxWire {
		return errors.New("penbridge: schema-binary frame must be UTF-8 and fit one 8 MiB message")
	}
	res, err := s.enqueueMessage(string(encodeSchemaBinary(sbStreamControl, 0, 0, []byte(text))), true)
	if err != nil {
		return err
	}
	return s.awaitWrite(res)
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
