package penbridge

import (
	"bufio"
	"bytes"
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

func makeTestIdentityAndNode(t *testing.T) (*mobile.Identity, *mobile.Node) {
	t.Helper()
	id, err := mobile.NewIdentity()
	if err != nil {
		t.Fatalf("NewIdentity: %v", err)
	}
	peer, err := mobile.NewIdentity()
	if err != nil {
		t.Fatalf("NewIdentity peer: %v", err)
	}
	node, err := mobile.NewNode(strings.Repeat("a", 26), peer.NoisePub(), "wss://relay.example")
	if err != nil {
		t.Fatalf("NewNode: %v", err)
	}
	return id, node
}

func serveRangePayload(req *http.Request, w io.Writer, payload []byte, contentType string) {
	total := len(payload)
	rangeHdr := req.Header.Get("Range")
	if rangeHdr != "" && strings.HasPrefix(strings.ToLower(rangeHdr), "bytes=") {
		spec := strings.TrimSpace(rangeHdr[6:])
		parts := strings.SplitN(spec, "-", 2)
		start, err1 := strconv.Atoi(parts[0])
		end := total - 1
		if len(parts) == 2 && parts[1] != "" {
			if parsedEnd, err2 := strconv.Atoi(parts[1]); err2 == nil {
				end = parsedEnd
			}
		}
		if err1 != nil || start < 0 || start >= total || end < start {
			_, _ = fmt.Fprintf(
				w,
				"HTTP/1.1 416 Range Not Satisfiable\r\nAccept-Ranges: bytes\r\nContent-Range: bytes */%d\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
				total,
			)
			return
		}
		if end >= total {
			end = total - 1
		}
		slice := payload[start : end+1]
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 206 Partial Content\r\nContent-Type: %s\r\nAccept-Ranges: bytes\r\nContent-Range: bytes %d-%d/%d\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			contentType,
			start,
			end,
			total,
			len(slice),
		)
		if req.Method != http.MethodHead {
			_, _ = w.Write(slice)
		}
		return
	}
	_, _ = fmt.Fprintf(
		w,
		"HTTP/1.1 200 OK\r\nContent-Type: %s\r\nAccept-Ranges: bytes\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
		contentType,
		total,
	)
	if req.Method != http.MethodHead {
		_, _ = w.Write(payload)
	}
}

func TestMediaProxyStreamsFirstBytesBeforeUpstreamFinishes(t *testing.T) {
	id, node := makeTestIdentityAndNode(t)
	firstChunk := bytes.Repeat([]byte("A"), 4096)
	restChunk := bytes.Repeat([]byte("B"), 8192)
	totalLen := len(firstChunk) + len(restChunk)
	releaseRest := make(chan struct{})

	proxy, err := newMediaProxyWithDialer(
		func(ctx context.Context, _ *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
			client, server := net.Pipe()
			go func() {
				defer server.Close()
				req, readErr := http.ReadRequest(bufio.NewReader(server))
				if readErr != nil {
					return
				}
				if req.URL.RequestURI() != "/api/assets/tok-vid/demo.mp4" {
					_, _ = fmt.Fprintf(server, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
					return
				}
				_, _ = fmt.Fprintf(
					server,
					"HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes 0-%d/%d\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
					totalLen-1,
					totalLen,
					totalLen,
				)
				_, _ = server.Write(firstChunk)
				// Hold the remaining 8 KiB until the HTTP client proves it ALREADY received the first 4 KiB.
				<-releaseRest
				_, _ = server.Write(restChunk)
			}()
			return client, nil
		},
		2*time.Second,
		2*time.Second,
	)
	if err != nil {
		t.Fatalf("newMediaProxyWithDialer: %v", err)
	}
	defer proxy.Close()

	routeURL, err := proxy.RegisterRoute(id, node, "goat2", "/api/assets/tok-vid/demo.mp4")
	if err != nil {
		t.Fatalf("RegisterRoute: %v", err)
	}
	if !strings.HasPrefix(routeURL, "http://127.0.0.1:") || !strings.HasSuffix(routeURL, "/demo.mp4") {
		t.Fatalf("unexpected proxy route URL: %q", routeURL)
	}

	req, _ := http.NewRequest(http.MethodGet, routeURL, nil)
	req.Header.Set("Range", "bytes=0-")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("GET proxy URL: %v", err)
	}
	defer resp.Body.Close()

	if resp.StatusCode != http.StatusPartialContent {
		t.Fatalf("status = %d, want 206", resp.StatusCode)
	}
	if resp.Header.Get("Content-Type") != "video/mp4" || resp.Header.Get("Accept-Ranges") != "bytes" {
		t.Fatalf("unexpected headers: ct=%q accept-ranges=%q", resp.Header.Get("Content-Type"), resp.Header.Get("Accept-Ranges"))
	}

	// Read the first 4 KiB while upstream is still blocked on releaseRest!
	gotFirst := make([]byte, len(firstChunk))
	if _, err := io.ReadFull(resp.Body, gotFirst); err != nil {
		t.Fatalf("reading first chunk before full upload failed: %v", err)
	}
	if !bytes.Equal(gotFirst, firstChunk) {
		t.Fatalf("first chunk bytes mismatch")
	}

	// Now release the remainder and verify full stream completes cleanly.
	close(releaseRest)
	gotRest, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatalf("reading remainder: %v", err)
	}
	if !bytes.Equal(gotRest, restChunk) {
		t.Fatalf("remainder bytes mismatch: got %d want %d", len(gotRest), len(restChunk))
	}
}

func TestMediaProxyHandlesRangeProbeSeekHead416AndSecurity(t *testing.T) {
	id, node := makeTestIdentityAndNode(t)
	payload := make([]byte, 1024)
	for i := range payload {
		payload[i] = byte((i*19 + 5) & 0xff)
	}
	var sawOrigin, sawCookie atomic.Bool

	proxy, err := newMediaProxyWithDialer(
		func(ctx context.Context, _ *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
			client, server := net.Pipe()
			go func() {
				defer server.Close()
				req, readErr := http.ReadRequest(bufio.NewReader(server))
				if readErr != nil {
					return
				}
				if req.Header.Get("Origin") != "" {
					sawOrigin.Store(true)
				}
				if req.Header.Get("Cookie") != "" {
					sawCookie.Store(true)
				}
				serveRangePayload(req, server, payload, "video/mp4")
			}()
			return client, nil
		},
		2*time.Second,
		2*time.Second,
	)
	if err != nil {
		t.Fatalf("newMediaProxyWithDialer: %v", err)
	}
	defer proxy.Close()

	routeURL, err := proxy.RegisterRoute(id, node, "goat2", "/api/assets/tok-1/movie.mp4")
	if err != nil {
		t.Fatalf("RegisterRoute: %v", err)
	}
	// Re-registering the same (node, service, path) deduplicates to the exact same URL.
	routeURL2, err := proxy.RegisterRoute(id, node, "goat2", "/api/assets/tok-1/movie.mp4")
	if err != nil || routeURL2 != routeURL {
		t.Fatalf("expected deduplicated route URL, got %q vs %q (err=%v)", routeURL2, routeURL, err)
	}

	// 1. AVPlayer-style 2-byte probe (bytes=0-1) + forbidden Origin/Cookie stripped.
	req, _ := http.NewRequest(http.MethodGet, routeURL, nil)
	req.Header.Set("Range", "bytes=0-1")
	req.Header.Set("Origin", "https://evil.example")
	req.Header.Set("Cookie", "secret=1")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("probe GET: %v", err)
	}
	probeBytes, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != 206 || resp.Header.Get("Content-Range") != "bytes 0-1/1024" || !bytes.Equal(probeBytes, payload[:2]) {
		t.Fatalf("probe mismatch: status=%d cr=%q bytes=%x", resp.StatusCode, resp.Header.Get("Content-Range"), probeBytes)
	}
	if sawOrigin.Load() || sawCookie.Load() {
		t.Fatalf("proxy leaked forbidden headers upstream: origin=%v cookie=%v", sawOrigin.Load(), sawCookie.Load())
	}

	// 2. Mid-video seek Range: bytes=500-599.
	reqSeek, _ := http.NewRequest(http.MethodGet, routeURL, nil)
	reqSeek.Header.Set("Range", "bytes=500-599")
	respSeek, err := http.DefaultClient.Do(reqSeek)
	if err != nil {
		t.Fatalf("seek GET: %v", err)
	}
	seekBytes, _ := io.ReadAll(respSeek.Body)
	respSeek.Body.Close()
	if respSeek.StatusCode != 206 || !bytes.Equal(seekBytes, payload[500:600]) {
		t.Fatalf("seek mismatch: status=%d len=%d", respSeek.StatusCode, len(seekBytes))
	}

	// 3. HEAD returns 200 with Content-Length and 0 body bytes.
	respHead, err := http.Head(routeURL)
	if err != nil {
		t.Fatalf("HEAD: %v", err)
	}
	headBody, _ := io.ReadAll(respHead.Body)
	respHead.Body.Close()
	if respHead.StatusCode != 200 || respHead.Header.Get("Content-Length") != "1024" || len(headBody) != 0 {
		t.Fatalf("HEAD mismatch: status=%d cl=%q body=%d", respHead.StatusCode, respHead.Header.Get("Content-Length"), len(headBody))
	}

	// 4. Out-of-bounds Range returns 416.
	req416, _ := http.NewRequest(http.MethodGet, routeURL, nil)
	req416.Header.Set("Range", "bytes=2000-2100")
	resp416, err := http.DefaultClient.Do(req416)
	if err != nil {
		t.Fatalf("416 GET: %v", err)
	}
	resp416.Body.Close()
	if resp416.StatusCode != 416 || resp416.Header.Get("Content-Range") != "bytes */1024" {
		t.Fatalf("416 mismatch: status=%d cr=%q", resp416.StatusCode, resp416.Header.Get("Content-Range"))
	}

	// 5. Security: wrong token -> 404; POST -> 405.
	badTokenURL := proxy.BaseURL() + "/m/wrong-token/route-id/movie.mp4"
	respBad, err := http.Get(badTokenURL)
	if err != nil {
		t.Fatalf("bad token GET: %v", err)
	}
	respBad.Body.Close()
	if respBad.StatusCode != 404 {
		t.Fatalf("bad token status = %d, want 404", respBad.StatusCode)
	}

	respPost, err := http.Post(routeURL, "text/plain", strings.NewReader("hi"))
	if err != nil {
		t.Fatalf("POST: %v", err)
	}
	respPost.Body.Close()
	if respPost.StatusCode != 405 {
		t.Fatalf("POST status = %d, want 405", respPost.StatusCode)
	}
}

func TestMediaProxyClientCancelClosesUpstreamStreamPromptly(t *testing.T) {
	id, node := makeTestIdentityAndNode(t)
	upstreamClosed := make(chan struct{})

	proxy, err := newMediaProxyWithDialer(
		func(ctx context.Context, _ *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
			client, server := net.Pipe()
			go func() {
				defer close(upstreamClosed)
				defer server.Close()
				_, err := http.ReadRequest(bufio.NewReader(server))
				if err != nil {
					return
				}
				_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n")
				_, _ = server.Write([]byte("head"))
				// Keep trying to read/wait until proxy closes the upstream stream on client cancel.
				_, _ = io.Copy(io.Discard, server)
			}()
			return client, nil
		},
		2*time.Second,
		2*time.Second,
	)
	if err != nil {
		t.Fatalf("newMediaProxyWithDialer: %v", err)
	}
	defer proxy.Close()

	routeURL, err := proxy.RegisterRoute(id, node, "goat2", "/api/assets/tok-cancel/long.mp4")
	if err != nil {
		t.Fatalf("RegisterRoute: %v", err)
	}

	ctx, cancel := context.WithCancel(context.Background())
	req, _ := http.NewRequestWithContext(ctx, http.MethodGet, routeURL, nil)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatalf("GET: %v", err)
	}
	head := make([]byte, 4)
	if _, err := io.ReadFull(resp.Body, head); err != nil {
		t.Fatalf("ReadFull head: %v", err)
	}
	cancel()
	_ = resp.Body.Close()

	select {
	case <-upstreamClosed:
	case <-time.After(2 * time.Second):
		t.Fatalf("upstream Pen stream was not closed after client cancelled")
	}
}

func TestMediaProxyIdleTimeoutAllowsSlowStreamAndAbortsStall(t *testing.T) {
	id, node := makeTestIdentityAndNode(t)
	var mode atomic.Int32 // 0 = slow progressing, 1 = stall

	proxy, err := newMediaProxyWithDialer(
		func(ctx context.Context, _ *mobile.Identity, _ *mobile.Node, _ string, _ time.Duration) (io.ReadWriteCloser, error) {
			client, server := net.Pipe()
			go func() {
				defer server.Close()
				_, err := http.ReadRequest(bufio.NewReader(server))
				if err != nil {
					return
				}
				if mode.Load() == 0 {
					_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 120\r\nConnection: close\r\n\r\n")
					chunk := bytes.Repeat([]byte("S"), 20)
					for i := 0; i < 6; i++ {
						time.Sleep(35 * time.Millisecond)
						if _, err := server.Write(chunk); err != nil {
							return
						}
					}
					return
				}
				_, _ = fmt.Fprintf(server, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n")
				_, _ = server.Write([]byte("stalled"))
				_, _ = io.Copy(io.Discard, server)
			}()
			return client, nil
		},
		2*time.Second,
		100*time.Millisecond,
	)
	if err != nil {
		t.Fatalf("newMediaProxyWithDialer: %v", err)
	}
	defer proxy.Close()

	routeURL, err := proxy.RegisterRoute(id, node, "goat2", "/api/assets/tok-idle/stream.mp4")
	if err != nil {
		t.Fatalf("RegisterRoute: %v", err)
	}

	// 1. Slow progressing stream (210ms > 100ms idle timeout) succeeds.
	resp, err := http.Get(routeURL)
	if err != nil {
		t.Fatalf("slow GET: %v", err)
	}
	got, err := io.ReadAll(resp.Body)
	resp.Body.Close()
	if err != nil || len(got) != 120 {
		t.Fatalf("slow stream failed: len=%d err=%v", len(got), err)
	}

	// 2. Stalled stream aborts cleanly under 100ms idle timeout.
	mode.Store(1)
	resp2, err := http.Get(routeURL)
	if err != nil {
		t.Fatalf("stall GET headers: %v", err)
	}
	got2, err2 := io.ReadAll(resp2.Body)
	resp2.Body.Close()
	if err2 == nil && len(got2) == 4096 {
		t.Fatalf("expected stalled stream to abort early, got all %d bytes", len(got2))
	}
}

// Playback reads a route's identity, node, service and path while RegisterRoute refreshes routes of
// one node ID, service and path for two phone identities. Each identity keeps its own URL, and each
// request uses one consistent snapshot taken under the proxy lock; run with -race to catch
// unsynchronized reads.
func TestMediaProxyPlaybackDuringReRegisterUsesConsistentRoute(t *testing.T) {
	idA, nodeA := makeTestIdentityAndNode(t)
	idB, nodeB := makeTestIdentityAndNode(t)
	if nodeA.NodeID() != nodeB.NodeID() {
		t.Fatalf("test needs two nodes with one node ID, got %q and %q", nodeA.NodeID(), nodeB.NodeID())
	}
	const reqPath = "/api/assets/tok-vid/race.mp4"
	payload := bytes.Repeat([]byte("R"), 2048)
	var mismatched atomic.Int32
	var dials atomic.Int32

	proxy, err := newMediaProxyWithDialer(
		func(ctx context.Context, id *mobile.Identity, node *mobile.Node, service string, _ time.Duration) (io.ReadWriteCloser, error) {
			dials.Add(1)
			if !((id == idA && node == nodeA) || (id == idB && node == nodeB)) || service != "goat2" {
				mismatched.Add(1)
			}
			client, server := net.Pipe()
			go func() {
				defer server.Close()
				req, readErr := http.ReadRequest(bufio.NewReader(server))
				if readErr != nil {
					return
				}
				if req.URL.RequestURI() != reqPath {
					_, _ = fmt.Fprintf(server, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
					return
				}
				serveRangePayload(req, server, payload, "video/mp4")
			}()
			return client, nil
		},
		5*time.Second,
		5*time.Second,
	)
	if err != nil {
		t.Fatalf("newMediaProxyWithDialer: %v", err)
	}
	defer proxy.Close()

	routeURL, err := proxy.RegisterRoute(idA, nodeA, "goat2", reqPath)
	if err != nil {
		t.Fatalf("RegisterRoute: %v", err)
	}
	routeURLB, err := proxy.RegisterRoute(idB, nodeB, "goat2", reqPath)
	if err != nil {
		t.Fatalf("RegisterRoute B: %v", err)
	}
	if routeURLB == routeURL {
		t.Fatal("two phone identities share one media URL")
	}
	urls := [2]string{routeURL, routeURLB}

	stop := make(chan struct{})
	registerDone := make(chan error, 1)
	go func() {
		pairs := [2]struct {
			id   *mobile.Identity
			node *mobile.Node
		}{{idA, nodeA}, {idB, nodeB}}
		for i := 0; ; i++ {
			select {
			case <-stop:
				registerDone <- nil
				return
			default:
			}
			pair := pairs[i%2]
			got, regErr := proxy.RegisterRoute(pair.id, pair.node, "goat2", reqPath)
			if regErr != nil {
				registerDone <- regErr
				return
			}
			if got != urls[i%2] {
				registerDone <- fmt.Errorf("re-register changed the route URL: %q -> %q", urls[i%2], got)
				return
			}
		}
	}()

	const players = 4
	const playsPerPlayer = 25
	client := &http.Client{Timeout: 10 * time.Second}
	var wg sync.WaitGroup
	playErrs := make(chan error, players*playsPerPlayer)
	for p := 0; p < players; p++ {
		wg.Add(1)
		go func(p int) {
			defer wg.Done()
			for i := 0; i < playsPerPlayer; i++ {
				req, _ := http.NewRequest(http.MethodGet, urls[(p+i)%2], nil)
				start := (p*playsPerPlayer + i) % len(payload)
				req.Header.Set("Range", fmt.Sprintf("bytes=%d-", start))
				resp, doErr := client.Do(req)
				if doErr != nil {
					playErrs <- doErr
					return
				}
				body, readErr := io.ReadAll(resp.Body)
				resp.Body.Close()
				if readErr != nil {
					playErrs <- readErr
					return
				}
				if resp.StatusCode != http.StatusPartialContent || !bytes.Equal(body, payload[start:]) {
					playErrs <- fmt.Errorf("play %d/%d: status %d, %d bytes", p, i, resp.StatusCode, len(body))
					return
				}
			}
		}(p)
	}
	wg.Wait()
	close(stop)
	if regErr := <-registerDone; regErr != nil {
		t.Fatalf("re-register: %v", regErr)
	}
	close(playErrs)
	for playErr := range playErrs {
		t.Errorf("playback: %v", playErr)
	}
	if got := dials.Load(); got != players*playsPerPlayer {
		t.Fatalf("dials = %d, want %d", got, players*playsPerPlayer)
	}
	if got := mismatched.Load(); got != 0 {
		t.Fatalf("%d dials got an identity and node from different registrations", got)
	}
}
