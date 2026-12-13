package penbridge

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
)

type pipeListener struct {
	conn net.Conn
	done chan struct{}
	once sync.Once
}

func (l *pipeListener) Accept() (net.Conn, error) {
	var c net.Conn
	l.once.Do(func() { c = l.conn })
	if c != nil {
		return c, nil
	}
	<-l.done
	return nil, net.ErrClosed
}
func (l *pipeListener) Close() error {
	select {
	case <-l.done:
	default:
		close(l.done)
	}
	return nil
}
func (l *pipeListener) Addr() net.Addr { return dummyAddr("server") }

func pair(t *testing.T) (*Socket, *websocket.Conn, net.Conn) {
	return pairAt(t, "/ws?x=1")
}

func pairAt(t *testing.T, path string) (*Socket, *websocket.Conn, net.Conn) {
	t.Helper()
	client, server := net.Pipe()
	listener := &pipeListener{conn: server, done: make(chan struct{})}
	accepted := make(chan *websocket.Conn, 1)
	failures := make(chan error, 1)
	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Host != "node-id" || r.URL.RequestURI() != path {
			failures <- io.ErrUnexpectedEOF
			return
		}
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			failures <- err
			return
		}
		accepted <- c
	})}
	go srv.Serve(listener)
	sock, err := openSocket(context.Background(), client, "node-id", path)
	if err != nil {
		t.Fatal(err)
	}
	var peer *websocket.Conn
	select {
	case peer = <-accepted:
	case err = <-failures:
		t.Fatal(err)
	}
	t.Cleanup(func() { client.Close(); server.Close(); listener.Close(); srv.Close() })
	return sock, peer, server
}
func TestRoundTrip(t *testing.T) {
	s, p, _ := pair(t)
	result := make(chan error, 1)
	go func() { result <- s.SendText("hello") }()
	typ, b, err := p.Read(context.Background())
	if err != nil || typ != websocket.MessageText || string(b) != "hello" {
		t.Fatalf("read: %v %q %v", typ, b, err)
	}
	if err = <-result; err != nil {
		t.Fatal(err)
	}
	go func() { result <- p.Write(context.Background(), websocket.MessageText, []byte("world")) }()
	text, err := s.RecvText()
	if err != nil || text != "world" {
		t.Fatalf("recv %q %v", text, err)
	}
	if err = <-result; err != nil {
		t.Fatal(err)
	}
}
func TestLimits(t *testing.T) {
	s, p, _ := pair(t)
	p.SetReadLimit(maxMessageBytes + 1)
	result := make(chan error, 1)
	msg := strings.Repeat("a", maxMessageBytes)
	go func() { result <- s.SendText(msg) }()
	_, b, err := p.Read(context.Background())
	if err != nil || len(b) != len(msg) {
		t.Fatalf("limit: %d %v", len(b), err)
	}
	if err = <-result; err != nil {
		t.Fatal(err)
	}
	if err = s.SendText(msg + "x"); err == nil {
		t.Fatal("oversized outgoing message accepted")
	}
}
func TestCleanClose(t *testing.T) {
	s, p, _ := pair(t)
	result := make(chan error, 1)
	go func() { result <- p.Close(websocket.StatusNormalClosure, "done") }()
	_, err := s.RecvText()
	if err == nil || err.Error() != "closed:1000:done" {
		t.Fatalf("close: %v", err)
	}
	if err = <-result; err != nil {
		t.Fatal(err)
	}
}
func TestBrokenEOF(t *testing.T) {
	s, _, raw := pair(t)
	raw.Close()
	_, err := s.RecvText()
	if err == nil || !strings.HasPrefix(err.Error(), "broken:") {
		t.Fatalf("unexpected: %v", err)
	}
}
func TestBinaryRefused(t *testing.T) {
	s, p, _ := pair(t)
	go p.Write(context.Background(), websocket.MessageBinary, []byte("bad"))
	go p.Read(context.Background())
	_, err := s.RecvText()
	if err == nil || !strings.Contains(err.Error(), "binary") {
		t.Fatalf("unexpected: %v", err)
	}
}
func TestConcurrentSend(t *testing.T) {
	s, p, _ := pair(t)
	const n = 20
	var wg sync.WaitGroup
	errs := make(chan error, n)
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func() { defer wg.Done(); errs <- s.SendText("message") }()
	}
	for i := 0; i < n; i++ {
		_, b, err := p.Read(context.Background())
		if err != nil || string(b) != "message" {
			t.Fatalf("read %q %v", b, err)
		}
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		if err != nil {
			t.Fatal(err)
		}
	}
}
func TestCloseIdempotent(t *testing.T) {
	s, p, _ := pair(t)
	go p.Read(context.Background())
	if err := s.Close(1000, "done"); err != nil {
		t.Fatal(err)
	}
	if err := s.Close(1000, "done"); err != nil {
		t.Fatal(err)
	}
}

func TestPeerEOFMidFrame(t *testing.T) {
	s, _, raw := pair(t)
	go func() { _, _ = raw.Write([]byte{0x81, 0x05, 'x'}); _ = raw.Close() }()
	_, err := s.RecvText()
	if err == nil || !strings.HasPrefix(err.Error(), "broken:") {
		t.Fatalf("unexpected: %v", err)
	}
}

// The phone takes host frames up to maxReceiveBytes (8 MiB, matching HOST_FRAME_MAX_BYTES C5-28).
// One byte more is refused.
func TestIncomingLimit(t *testing.T) {
	s, p, _ := pair(t)
	p.SetReadLimit(maxReceiveBytes + 1)
	result := make(chan error, 1)
	go func() {
		result <- p.Write(context.Background(), websocket.MessageText, []byte(strings.Repeat("a", maxReceiveBytes)))
	}()
	text, err := s.RecvText()
	if err != nil || len(text) != maxReceiveBytes {
		t.Fatalf("8 MiB host frame: %d %v", len(text), err)
	}
	if err := <-result; err != nil {
		t.Fatal(err)
	}
	go func() {
		result <- p.Write(context.Background(), websocket.MessageText, []byte(strings.Repeat("b", maxReceiveBytes+1)))
	}()
	go p.Read(context.Background())
	_, err = s.RecvText()
	if err == nil {
		t.Fatal("oversized incoming message accepted")
	}
	<-result
}

type observingWriteConn struct {
	io.ReadWriteCloser
	mu      sync.Mutex
	onWrite chan struct{}
}

func (c *observingWriteConn) armWriteSignal() <-chan struct{} {
	ch := make(chan struct{})
	c.mu.Lock()
	c.onWrite = ch
	c.mu.Unlock()
	return ch
}

func (c *observingWriteConn) Write(p []byte) (int, error) {
	c.mu.Lock()
	ch := c.onWrite
	c.onWrite = nil
	c.mu.Unlock()
	if ch != nil {
		close(ch)
	}
	return c.ReadWriteCloser.Write(p)
}

func pairWithWriteTimeout(t *testing.T, writeTimeout time.Duration) (*Socket, *websocket.Conn, *observingWriteConn) {
	t.Helper()
	client, server := net.Pipe()
	obs := &observingWriteConn{ReadWriteCloser: client}
	listener := &pipeListener{conn: server, done: make(chan struct{})}
	accepted := make(chan *websocket.Conn, 1)
	failures := make(chan error, 1)
	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			failures <- err
			return
		}
		accepted <- c
	})}
	go srv.Serve(listener)
	sock, err := openSocketWithTimeout(context.Background(), obs, "node-id", "/ws?x=1", writeTimeout)
	if err != nil {
		t.Fatal(err)
	}
	var peer *websocket.Conn
	select {
	case peer = <-accepted:
	case err = <-failures:
		t.Fatal(err)
	}
	t.Cleanup(func() { client.Close(); server.Close(); listener.Close(); srv.Close() })
	return sock, peer, obs
}

func TestSendTextStallBoundedTimeoutNoDeadlockOrLeak(t *testing.T) {
	s, _, _ := pairWithWriteTimeout(t, 120*time.Millisecond)
	// Peer never reads, simulating a stalled cellular link.
	done := make(chan error, 1)
	go func() {
		done <- s.SendText("stalled-payload")
	}()
	select {
	case err := <-done:
		if err == nil || !errors.Is(err, errWriteTimeout) {
			t.Fatalf("stalled SendText err = %v, want %v", err, errWriteTimeout)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("stalled SendText blocked past bounded write timeout")
	}

	// Write worker must exit cleanly without leaking goroutines, and subsequent ops must not deadlock.
	select {
	case <-s.writerDone:
	case <-time.After(1 * time.Second):
		t.Fatal("write worker goroutine leaked after write timeout")
	}

	if err := s.SendText("after-stall"); err == nil {
		t.Fatal("SendText after stalled teardown unexpectedly succeeded")
	}
	closeDone := make(chan error, 1)
	go func() { closeDone <- s.Close(1000, "cleanup") }()
	select {
	case <-closeDone:
	case <-time.After(1 * time.Second):
		t.Fatal("Close deadlocked after write timeout")
	}
}

func TestCloseUnblocksStalledSendPromptly(t *testing.T) {
	s, _, obs := pairWithWriteTimeout(t, 5*time.Second)
	writeEntered := obs.armWriteSignal()
	sendDone := make(chan error, 1)
	go func() {
		sendDone <- s.SendText("blocked-by-stall")
	}()
	// Wait deterministically until the write worker has actually entered the stalled pipe write.
	select {
	case <-writeEntered:
	case <-time.After(2 * time.Second):
		t.Fatal("write worker did not enter stalled Write")
	}

	start := time.Now()
	closeDone := make(chan error, 1)
	go func() { closeDone <- s.Close(1000, "cancel") }()
	select {
	case <-closeDone:
	case <-time.After(1 * time.Second):
		t.Fatal("Close blocked while a peer write was stalled")
	}
	select {
	case err := <-sendDone:
		if err == nil {
			t.Fatal("stalled SendText unexpectedly succeeded after Close")
		}
	case <-time.After(1 * time.Second):
		t.Fatal("stalled SendText did not unblock after Close")
	}
	if elapsed := time.Since(start); elapsed > 2*time.Second {
		t.Fatalf("Close took %v to abort stalled write", elapsed)
	}
	select {
	case <-s.writerDone:
	case <-time.After(1 * time.Second):
		t.Fatal("write worker goroutine did not exit after Close")
	}
}

func TestSendTextPreservesStrictFIFOOrder(t *testing.T) {
	s, p, _ := pairWithWriteTimeout(t, 2*time.Second)
	const count = 20
	results := make([]<-chan error, 0, count)
	for i := 0; i < count; i++ {
		res, err := s.enqueueWrite(fmt.Sprintf("frame-%02d", i))
		if err != nil {
			t.Fatalf("enqueue %d: %v", i, err)
		}
		results = append(results, res)
	}
	for i := 0; i < count; i++ {
		want := fmt.Sprintf("frame-%02d", i)
		typ, b, err := p.Read(context.Background())
		if err != nil || typ != websocket.MessageText || string(b) != want {
			t.Fatalf("frame %d: got %q (%v), want %q", i, string(b), err, want)
		}
		if err := <-results[i]; err != nil {
			t.Fatalf("frame %d send err: %v", i, err)
		}
	}
	go p.Read(context.Background())
	if err := s.Close(1000, "done"); err != nil {
		t.Fatal(err)
	}
	<-s.writerDone
}

func TestLocalCloseReportsCleanCodeAndReason(t *testing.T) {
	s, srv, _ := pair(t)
	recvErr := make(chan error, 1)
	go func() {
		_, err := s.RecvText()
		recvErr <- err
	}()
	peerErr := make(chan error, 1)
	go func() {
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		_, _, err := srv.Read(ctx)
		peerErr <- err
	}()
	time.Sleep(20 * time.Millisecond)
	if err := s.Close(1000, "governor-evicted"); err != nil {
		t.Fatalf("Close returned error: %v", err)
	}
	select {
	case err := <-recvErr:
		if err == nil || err.Error() != "closed:1000:governor-evicted" {
			t.Fatalf("expected clean local close error, got: %v", err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("RecvText remained blocked after local Close")
	}
	select {
	case err := <-peerErr:
		var ce websocket.CloseError
		if !errors.As(err, &ce) || ce.Code != websocket.StatusNormalClosure || ce.Reason != "governor-evicted" {
			t.Fatalf("expected peer to observe close frame 1000/governor-evicted, got: %v", err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("peer Read remained blocked after local Close")
	}
}

type relayErrorStream struct {
	io.ReadWriteCloser
	mu      sync.Mutex
	readErr error
}

func (r *relayErrorStream) setReadErr(err error) {
	r.mu.Lock()
	r.readErr = err
	r.mu.Unlock()
}

func (r *relayErrorStream) Read(p []byte) (int, error) {
	n, err := r.ReadWriteCloser.Read(p)
	if err != nil {
		r.mu.Lock()
		injected := r.readErr
		r.mu.Unlock()
		if injected != nil {
			return 0, injected
		}
	}
	return n, err
}

func TestMidStreamRelayOverCap4430ReportsClosed4430(t *testing.T) {
	client, server := net.Pipe()
	wrapped := &relayErrorStream{ReadWriteCloser: client}
	listener := &pipeListener{conn: server, done: make(chan struct{})}
	accepted := make(chan *websocket.Conn, 1)
	failures := make(chan error, 1)
	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		c, err := websocket.Accept(w, r, nil)
		if err != nil {
			failures <- err
			return
		}
		accepted <- c
	})}
	go srv.Serve(listener)
	sock, err := openSocket(context.Background(), wrapped, "node-id", "/ws")
	if err != nil {
		t.Fatal(err)
	}
	var peer *websocket.Conn
	select {
	case peer = <-accepted:
	case err = <-failures:
		t.Fatal(err)
	}
	defer func() {
		client.Close()
		server.Close()
		listener.Close()
		srv.Close()
	}()

	// Prove the socket is already open and exchanging traffic before 4430 arrives.
	writeDone := make(chan error, 1)
	go func() { writeDone <- peer.Write(context.Background(), websocket.MessageText, []byte("before-cap")) }()
	got, err := sock.RecvText()
	if err != nil || got != "before-cap" {
		t.Fatalf("initial RecvText = %q, err=%v", got, err)
	}
	if err := <-writeDone; err != nil {
		t.Fatal(err)
	}

	// Simulate the relay terminating the underlying Pen stream mid-session with close code 4430.
	wrapped.setReadErr(fakeCloseErr{code: 4430, msg: "closed 4430"})
	_ = server.Close()

	_, err = sock.RecvText()
	if err == nil {
		t.Fatal("expected RecvText to fail with closed:4430")
	}
	if err.Error() != "closed:4430:ERR_PEN_OVER_CAP" {
		t.Fatalf("RecvText error = %q, want closed:4430:ERR_PEN_OVER_CAP", err.Error())
	}
	if CloseCodeOf(err) != 4430 {
		t.Fatalf("CloseCodeOf(err) = %d, want 4430", CloseCodeOf(err))
	}
}

func TestSpeechFrames(t *testing.T) {
	ordinary, _, _ := pair(t)
	if ordinary.SendSpeech("AQACAA==") == nil {
		t.Fatal("raw binary on machine socket")
	}
	for _, path := range []string{"/ws/speech/session", "/ws/speech/live/session"} {
		socket, peer, _ := pairAt(t, path)
		for _, bad := range []string{"", "not base64", "AA==", strings.Repeat("A", 24000)} {
			if socket.SendSpeech(bad) == nil {
				t.Fatal("accepted invalid audio")
			}
		}
		done := make(chan error, 1)
		go func() { done <- socket.SendSpeech("AQACAA==") }()
		typ, data, err := peer.Read(context.Background())
		if err != nil || typ != websocket.MessageBinary || string(data) != "\x01\x00\x02\x00" {
			t.Fatalf("PCM write failed: %v", err)
		}
		if err := <-done; err != nil {
			t.Fatal(err)
		}
	}
}
