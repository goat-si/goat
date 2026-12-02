package penbridge

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func startPipeHTTPServer(t *testing.T, handler func(req *http.Request, w io.Writer)) (net.Conn, <-chan error) {
	t.Helper()
	client, server := net.Pipe()
	done := make(chan error, 1)
	go func() {
		defer server.Close()
		req, err := http.ReadRequest(bufio.NewReader(server))
		if err != nil {
			done <- err
			return
		}
		handler(req, server)
		done <- nil
	}()
	return client, done
}

func TestFetchToSinkStreamsBinaryPayloadAndHeaders(t *testing.T) {
	payload := make([]byte, 2*1024*1024+137)
	for i := range payload {
		payload[i] = byte((i*31 + 17) & 0xff)
	}

	var gotMethod, gotURI, gotHost, gotRange string
	client, serverDone := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		gotMethod = req.Method
		gotURI = req.RequestURI
		gotHost = req.Host
		gotRange = req.Header.Get("Range")
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nX-Asset-Id: asset-42\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			len(payload),
		)
		_, _ = w.Write(payload)
	})

	sinkPath := filepath.Join(t.TempDir(), "nested", "binary.bin")
	res, err := fetchToSinkOverStream(
		context.Background(),
		client,
		"node-abc",
		"GET",
		"/api/assets/tok/binary.bin?v=2",
		`{"Range":"bytes=0-100"}`,
		sinkPath,
		0,
	)
	if err != nil {
		t.Fatalf("fetchToSinkOverStream failed: %v", err)
	}
	if err := <-serverDone; err != nil {
		t.Fatalf("server error: %v", err)
	}
	if gotMethod != "GET" || gotURI != "/api/assets/tok/binary.bin?v=2" || gotHost != "node-abc" || gotRange != "bytes=0-100" {
		t.Fatalf("unexpected request: method=%q uri=%q host=%q range=%q", gotMethod, gotURI, gotHost, gotRange)
	}
	if res.Status() != 200 || res.ContentType() != "application/octet-stream" || res.BytesWritten() != int64(len(payload)) {
		t.Fatalf("unexpected result: status=%d contentType=%q bytes=%d", res.Status(), res.ContentType(), res.BytesWritten())
	}
	var hdrs map[string]string
	if err := json.Unmarshal([]byte(res.HeadersJSON()), &hdrs); err != nil {
		t.Fatalf("invalid headers json: %v", err)
	}
	if hdrs["x-asset-id"] != "asset-42" {
		t.Fatalf("missing x-asset-id header: %+v", hdrs)
	}
	written, err := os.ReadFile(sinkPath)
	if err != nil {
		t.Fatalf("read sink file: %v", err)
	}
	if !bytes.Equal(written, payload) {
		t.Fatalf("sink bytes mismatch: got %d bytes, want %d", len(written), len(payload))
	}
}

func TestFetchToSinkNon2xxDoesNotWriteSinkFile(t *testing.T) {
	client, serverDone := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		body := `{"error":"not found"}`
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s",
			len(body),
			body,
		)
	})
	sinkPath := filepath.Join(t.TempDir(), "missing.png")
	res, err := fetchToSinkOverStream(context.Background(), client, "node-1", "GET", "/api/assets/missing", "", sinkPath, 0)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if err := <-serverDone; err != nil {
		t.Fatalf("server error: %v", err)
	}
	if res.Status() != 404 || res.BytesWritten() != 0 {
		t.Fatalf("unexpected non-2xx result: status=%d bytes=%d", res.Status(), res.BytesWritten())
	}
	if _, statErr := os.Stat(sinkPath); !errors.Is(statErr, os.ErrNotExist) {
		t.Fatalf("sink file should not exist for 404 response, stat err=%v", statErr)
	}
}

func TestFetchToSinkEnforcesMaxBytesAndCleansTempFile(t *testing.T) {
	payload := bytes.Repeat([]byte("A"), 2048)
	client, _ := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			len(payload),
		)
		_, _ = w.Write(payload)
	})
	dir := t.TempDir()
	sinkPath := filepath.Join(dir, "too-big.bin")
	_, err := fetchToSinkOverStream(context.Background(), client, "node-1", "GET", "/big", "", sinkPath, 1024)
	if err == nil || !strings.Contains(err.Error(), "exceeds maxBytes") {
		t.Fatalf("expected maxBytes error, got %v", err)
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatalf("readdir: %v", err)
	}
	if len(entries) != 0 {
		t.Fatalf("expected temp file cleanup, found %d files", len(entries))
	}
}

func TestUploadStreamsLargeFileAndReturnsResponse(t *testing.T) {
	payload := make([]byte, 1500*1024+19)
	for i := range payload {
		payload[i] = byte((i*13 + 7) & 0xff)
	}
	srcPath := filepath.Join(t.TempDir(), "upload.bin")
	if err := os.WriteFile(srcPath, payload, 0o600); err != nil {
		t.Fatalf("write source file: %v", err)
	}
	f, err := os.Open(srcPath)
	if err != nil {
		t.Fatalf("open source file: %v", err)
	}
	defer f.Close()

	var gotMethod, gotContentType string
	var gotBody []byte
	client, serverDone := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		gotMethod = req.Method
		gotContentType = req.Header.Get("Content-Type")
		gotBody, _ = io.ReadAll(req.Body)
		respBody := `{"uploaded":true}`
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nX-Receipt: ok-1\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s",
			len(respBody),
			respBody,
		)
	})

	res, err := uploadStreamOverStream(
		context.Background(),
		client,
		"node-up",
		"PUT",
		"/api/attachments/upload?token=abc",
		`{"Content-Type":"application/pdf"}`,
		f,
		int64(len(payload)),
	)
	if err != nil {
		t.Fatalf("upload failed: %v", err)
	}
	if err := <-serverDone; err != nil {
		t.Fatalf("server error: %v", err)
	}
	if gotMethod != "PUT" || gotContentType != "application/pdf" || !bytes.Equal(gotBody, payload) {
		t.Fatalf("uploaded payload mismatch: method=%q ct=%q len=%d", gotMethod, gotContentType, len(gotBody))
	}
	if res.Status() != 201 || res.ContentType() != "application/json" || res.Body() != `{"uploaded":true}` {
		t.Fatalf("unexpected upload result: status=%d ct=%q body=%q", res.Status(), res.ContentType(), res.Body())
	}
}

func TestUploadNon2xxAndEmptyBody(t *testing.T) {
	client, serverDone := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		body, _ := io.ReadAll(req.Body)
		if len(body) != 0 {
			t.Errorf("expected empty body, got %d bytes", len(body))
		}
		errBody := `{"error":"unauthorized"}`
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s",
			len(errBody),
			errBody,
		)
	})
	res, err := uploadStreamOverStream(context.Background(), client, "node-1", "POST", "/api/voice/transcribe", "", nil, 0)
	if err != nil {
		t.Fatalf("unexpected transport error: %v", err)
	}
	if err := <-serverDone; err != nil {
		t.Fatalf("server error: %v", err)
	}
	if res.Status() != 401 || res.Body() != `{"error":"unauthorized"}` {
		t.Fatalf("unexpected response: status=%d body=%q", res.Status(), res.Body())
	}
}

func TestHTTPTunnelRejectsInvalidPathsHeadersAndMethods(t *testing.T) {
	for _, badPath := range []string{"", "api/assets", "//evil.example/x", "/ok\r\nEvil: 1", "/ok\nnext", "/bad\x00path"} {
		c, s := net.Pipe()
		_ = s.Close()
		if _, err := fetchToSinkOverStream(context.Background(), c, "n", "GET", badPath, "", filepath.Join(t.TempDir(), "x"), 0); err == nil {
			t.Fatalf("expected path %q to be rejected", badPath)
		}
	}
	for _, badHeaders := range []string{
		`not-json`,
		`{"Bad Header":"ok"}`,
		`{"X-Inject":"a\r\nB: c"}`,
		`{"Host":"spoof.example"}`,
		`{"Transfer-Encoding":"chunked"}`,
		`{"Content-Length":"10"}`,
		`{"Connection":"keep-alive"}`,
	} {
		c, s := net.Pipe()
		_ = s.Close()
		if _, err := uploadStreamOverStream(context.Background(), c, "n", "POST", "/ok", badHeaders, strings.NewReader("hi"), 2); err == nil {
			t.Fatalf("expected headers %q to be rejected", badHeaders)
		}
	}
	c, s := net.Pipe()
	_ = s.Close()
	if _, err := fetchToSinkOverStream(context.Background(), c, "n", "POST", "/ok", "", filepath.Join(t.TempDir(), "x"), 0); err == nil {
		t.Fatalf("expected POST to be rejected by fetchToSink")
	}
	c2, s2 := net.Pipe()
	_ = s2.Close()
	if _, err := uploadStreamOverStream(context.Background(), c2, "n", "GET", "/ok", "", nil, 0); err == nil {
		t.Fatalf("expected GET to be rejected by upload")
	}
}

func TestHTTPTunnelTimeoutCancelsHungServer(t *testing.T) {
	client, server := net.Pipe()
	defer server.Close()
	ready := make(chan struct{})
	go func() {
		_, _ = http.ReadRequest(bufio.NewReader(server))
		close(ready)
		// Hold the stream open until closed by the client's timeout.
		_, _ = io.Copy(io.Discard, server)
	}()

	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	_, err := fetchToSinkOverStream(ctx, client, "node-1", "GET", "/slow", "", filepath.Join(t.TempDir(), "slow.bin"), 0)
	if err == nil {
		t.Fatalf("expected timeout error")
	}
	select {
	case <-ready:
	case <-time.After(2 * time.Second):
		t.Fatalf("server did not read request")
	}
}
