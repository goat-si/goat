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

func TestFetchToSinkNon2xxPreservesBoundedErrorBody(t *testing.T) {
	body := `{"error":"not found"}`
	client, serverDone := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s",
			len(body),
			body,
		)
	})
	sinkPath := filepath.Join(t.TempDir(), "missing.json")
	res, err := fetchToSinkOverStream(context.Background(), client, "node-1", "GET", "/api/assets/missing", "", sinkPath, 0)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if err := <-serverDone; err != nil {
		t.Fatalf("server error: %v", err)
	}
	if res.Status() != 404 || res.BytesWritten() != int64(len(body)) {
		t.Fatalf("unexpected non-2xx result: status=%d bytes=%d", res.Status(), res.BytesWritten())
	}
	written, readErr := os.ReadFile(sinkPath)
	if readErr != nil {
		t.Fatalf("expected error body written to sink file: %v", readErr)
	}
	if string(written) != body {
		t.Fatalf("error body mismatch: got %q, want %q", string(written), body)
	}

	// Oversized 500 error body is truncated cleanly to 64 KiB without failing the response.
	bigErr := bytes.Repeat([]byte("E"), maxErrorResponseBytes+8192)
	client2, _ := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 500 Internal Server Error\r\nContent-Type: text/plain\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			len(bigErr),
		)
		_, _ = w.Write(bigErr)
	})
	sinkPath2 := filepath.Join(t.TempDir(), "err500.txt")
	res2, err := fetchToSinkOverStream(context.Background(), client2, "node-1", "GET", "/api/boom", "", sinkPath2, 0)
	if err != nil {
		t.Fatalf("unexpected error for oversized 500 body: %v", err)
	}
	if res2.Status() != 500 || res2.BytesWritten() != maxErrorResponseBytes {
		t.Fatalf("expected truncated 64 KiB error body, got status=%d bytes=%d", res2.Status(), res2.BytesWritten())
	}
	written2, readErr2 := os.ReadFile(sinkPath2)
	if readErr2 != nil || len(written2) != maxErrorResponseBytes {
		t.Fatalf("expected 64 KiB file on disk, len=%d err=%v", len(written2), readErr2)
	}

	// HEAD never writes sinkPath even on 404.
	client3, serverDone3 := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			len(body),
		)
	})
	sinkPath3 := filepath.Join(t.TempDir(), "head-missing.json")
	res3, err := fetchToSinkOverStream(context.Background(), client3, "node-1", "HEAD", "/api/assets/missing", "", sinkPath3, 0)
	if err != nil {
		t.Fatalf("unexpected HEAD error: %v", err)
	}
	if err := <-serverDone3; err != nil {
		t.Fatalf("server HEAD error: %v", err)
	}
	if res3.Status() != 404 || res3.BytesWritten() != 0 {
		t.Fatalf("unexpected HEAD result: status=%d bytes=%d", res3.Status(), res3.BytesWritten())
	}
	if _, statErr := os.Stat(sinkPath3); !errors.Is(statErr, os.ErrNotExist) {
		t.Fatalf("HEAD should not create sink file, stat err=%v", statErr)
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
		`{"Origin":"https://evil.example"}`,
		`{"Cookie":"session=secret"}`,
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

func TestHTTPTunnelIdleTimeoutAllowsSlowProgressingTransferAndAbortsStall(t *testing.T) {
	// 1. Slow progressing transfer: 6 chunks of 64 bytes spaced 35ms apart (210ms total)
	// must SUCCEED with a 100ms idle timeout because progress arrives every 35ms.
	client, server := net.Pipe()
	defer server.Close()
	reqReady := make(chan struct{})
	chunkSize := 64
	chunks := 6
	totalLen := chunkSize * chunks
	go func() {
		defer server.Close()
		_, err := http.ReadRequest(bufio.NewReader(server))
		if err != nil {
			return
		}
		close(reqReady)
		_, _ = fmt.Fprintf(
			server,
			"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			totalLen,
		)
		chunk := bytes.Repeat([]byte("V"), chunkSize)
		for i := 0; i < chunks; i++ {
			time.Sleep(35 * time.Millisecond)
			if _, err := server.Write(chunk); err != nil {
				return
			}
		}
	}()

	sinkPath := filepath.Join(t.TempDir(), "slow-progress.mp4")
	res, err := fetchToSinkOverStreamWithIdle(
		context.Background(),
		client,
		"node-1",
		"GET",
		"/api/assets/tok/slow.mp4",
		"",
		sinkPath,
		0,
		100*time.Millisecond,
		false,
		false,
	)
	<-reqReady
	if err != nil {
		t.Fatalf("expected slow progressing transfer to succeed under 100ms idle timeout, got: %v", err)
	}
	if res.Status() != 200 || res.BytesWritten() != int64(totalLen) {
		t.Fatalf("unexpected result: status=%d bytes=%d", res.Status(), res.BytesWritten())
	}

	// 2. Stalled transfer: sends 1 chunk then stalls forever -> must abort on 100ms idle timeout.
	client2, server2 := net.Pipe()
	defer server2.Close()
	stallReady := make(chan struct{})
	go func() {
		defer server2.Close()
		_, err := http.ReadRequest(bufio.NewReader(server2))
		if err != nil {
			return
		}
		close(stallReady)
		_, _ = fmt.Fprintf(
			server2,
			"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n",
		)
		_, _ = server2.Write([]byte("partial-data"))
		_, _ = io.Copy(io.Discard, server2)
	}()

	sinkPath2 := filepath.Join(t.TempDir(), "stalled.mp4")
	_, stallErr := fetchToSinkOverStreamWithIdle(
		context.Background(),
		client2,
		"node-1",
		"GET",
		"/api/assets/tok/stalled.mp4",
		"",
		sinkPath2,
		0,
		100*time.Millisecond,
		false,
		false,
	)
	<-stallReady
	if stallErr == nil || !strings.Contains(stallErr.Error(), "timeout") {
		t.Fatalf("expected idle timeout error on stalled transfer, got: %v", stallErr)
	}
}

func TestHTTPTunnelKeepPartialAndAppendOn206Resume(t *testing.T) {
	full := make([]byte, 1024)
	for i := range full {
		full[i] = byte((i*17 + 3) & 0xff)
	}
	dir := t.TempDir()
	partPath := filepath.Join(dir, "video.mp4.part")
	strongETag := `"v1-strong-etag"`

	// Attempt 1: server sends first 400 bytes of 1024 with strong ETag then drops the stream.
	c1, s1 := net.Pipe()
	go func() {
		_, _ = http.ReadRequest(bufio.NewReader(s1))
		_, _ = fmt.Fprintf(
			s1,
			"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nETag: %s\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			strongETag,
			len(full),
		)
		_, _ = s1.Write(full[:400])
		_ = s1.Close()
	}()
	_, err1 := fetchToSinkOverStreamWithIdle(
		context.Background(),
		c1,
		"node-1",
		"GET",
		"/api/assets/tok/video.mp4",
		"",
		partPath,
		0,
		2*time.Second,
		true,
		false,
	)
	if err1 == nil {
		t.Fatalf("expected truncated stream error on attempt 1")
	}
	gotPartial, readErr := os.ReadFile(partPath)
	if readErr != nil || !bytes.Equal(gotPartial, full[:400]) {
		t.Fatalf("expected 400 partial bytes preserved on disk, got len=%d err=%v", len(gotPartial), readErr)
	}
	savedETag, ok := readETagSidecar(partPath)
	if !ok || savedETag != strongETag {
		t.Fatalf("expected strong ETag sidecar %q, got %q (ok=%v)", strongETag, savedETag, ok)
	}

	// Attempt 2: client requests Range: bytes=400- + If-Range with appendOn206=true, receives matching ETag 206.
	var gotRange, gotIfRange string
	c2, s2Done := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		gotRange = req.Header.Get("Range")
		gotIfRange = req.Header.Get("If-Range")
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nETag: %s\r\nContent-Range: bytes 400-1023/1024\r\nContent-Length: %d\r\nConnection: close\r\n\r\n",
			strongETag,
			len(full)-400,
		)
		_, _ = w.Write(full[400:])
	})
	res2, err2 := fetchToSinkOverStreamWithIdle(
		context.Background(),
		c2,
		"node-1",
		"GET",
		"/api/assets/tok/video.mp4",
		fmt.Sprintf(`{"Range":"bytes=400-","If-Range":%q}`, strongETag),
		partPath,
		0,
		2*time.Second,
		true,
		true,
	)
	if err2 != nil {
		t.Fatalf("resume attempt 2 failed: %v", err2)
	}
	if err := <-s2Done; err != nil {
		t.Fatalf("server 2 error: %v", err)
	}
	if gotRange != "bytes=400-" || gotIfRange != strongETag {
		t.Fatalf("expected Range bytes=400- + If-Range %q, got %q / %q", strongETag, gotRange, gotIfRange)
	}
	if res2.Status() != 206 || res2.BytesWritten() != 624 {
		t.Fatalf("unexpected resume result: status=%d bytes=%d", res2.Status(), res2.BytesWritten())
	}
	assembled, readErr2 := os.ReadFile(partPath)
	if readErr2 != nil || !bytes.Equal(assembled, full) {
		t.Fatalf("assembled file mismatch: len=%d err=%v", len(assembled), readErr2)
	}

	// Negative case 1: partial response WITHOUT strong ETag (or weak ETag) is NOT retained on disk.
	noEtagPart := filepath.Join(dir, "no-etag.mp4.part")
	c3, s3 := net.Pipe()
	go func() {
		_, _ = http.ReadRequest(bufio.NewReader(s3))
		_, _ = fmt.Fprintf(
			s3,
			"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nETag: W/\"weak\"\r\nContent-Length: 1024\r\nConnection: close\r\n\r\n",
		)
		_, _ = s3.Write(full[:200])
		_ = s3.Close()
	}()
	if _, err := fetchToSinkOverStreamWithIdle(context.Background(), c3, "node-1", "GET", "/api/assets/tok/weak.mp4", "", noEtagPart, 0, 2*time.Second, true, false); err == nil {
		t.Fatalf("expected error on truncated weak-etag stream")
	}
	if _, statErr := os.Stat(noEtagPart); !errors.Is(statErr, os.ErrNotExist) {
		t.Fatalf("weak ETag partial must not be kept, statErr=%v", statErr)
	}

	// Negative case 2: 206 with mismatched ETag refuses to splice and deletes partial + sidecar.
	mismatchPart := filepath.Join(dir, "mismatch.mp4.part")
	if err := os.WriteFile(mismatchPart, full[:400], 0o600); err != nil {
		t.Fatalf("write mismatchPart: %v", err)
	}
	if err := writeETagSidecar(mismatchPart, `"old-v1"`); err != nil {
		t.Fatalf("writeETagSidecar: %v", err)
	}
	c4, _ := startPipeHTTPServer(t, func(req *http.Request, w io.Writer) {
		_, _ = fmt.Fprintf(
			w,
			"HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nETag: \"new-v2\"\r\nContent-Range: bytes 400-1023/1024\r\nContent-Length: 624\r\nConnection: close\r\n\r\n",
		)
		_, _ = w.Write(bytes.Repeat([]byte("X"), 624))
	})
	if _, err := fetchToSinkOverStreamWithIdle(context.Background(), c4, "node-1", "GET", "/api/assets/tok/video.mp4", `{"Range":"bytes=400-","If-Range":"\"old-v1\""}`, mismatchPart, 0, 2*time.Second, true, true); err == nil || !strings.Contains(err.Error(), "validator mismatch") {
		t.Fatalf("expected validator mismatch error, got %v", err)
	}
	if _, statErr := os.Stat(mismatchPart); !errors.Is(statErr, os.ErrNotExist) {
		t.Fatalf("expected mismatched partial deleted, statErr=%v", statErr)
	}
}
