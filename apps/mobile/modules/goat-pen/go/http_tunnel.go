package penbridge

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

const (
	defaultHTTPTimeoutMs    = 30_000
	maxHTTPTimeoutMs        = 120_000
	maxHTTPTransferDuration = 30 * time.Minute
	defaultMaxResponseBytes = 128 * 1024 * 1024
	hardMaxResponseBytes    = 256 * 1024 * 1024
	maxErrorResponseBytes   = 64 * 1024
	maxUploadRequestBytes   = 128 * 1024 * 1024
	maxUploadResponseBytes  = 8 * 1024 * 1024
)

// HTTPFetchResult is the gomobile-compatible result of FetchToSink.
type HTTPFetchResult struct {
	status       int
	headersJSON  string
	contentType  string
	bytesWritten int64
}

func (r *HTTPFetchResult) Status() int         { return r.status }
func (r *HTTPFetchResult) HeadersJSON() string { return r.headersJSON }
func (r *HTTPFetchResult) ContentType() string { return r.contentType }
func (r *HTTPFetchResult) BytesWritten() int64 { return r.bytesWritten }

// HTTPUploadResult is the gomobile-compatible result of UploadFile / UploadBytes.
type HTTPUploadResult struct {
	status      int
	headersJSON string
	contentType string
	body        string
}

func (r *HTTPUploadResult) Status() int         { return r.status }
func (r *HTTPUploadResult) HeadersJSON() string { return r.headersJSON }
func (r *HTTPUploadResult) ContentType() string { return r.contentType }
func (r *HTTPUploadResult) Body() string        { return r.body }

var forbiddenRequestHeaders = map[string]struct{}{
	"host":              {},
	"origin":            {},
	"cookie":            {},
	"transfer-encoding": {},
	"content-length":    {},
	"connection":        {},
	"upgrade":           {},
	"proxy-connection":  {},
	"te":                {},
}

func isValidHeaderToken(name string) bool {
	if name == "" {
		return false
	}
	for i := 0; i < len(name); i++ {
		c := name[i]
		if (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') {
			continue
		}
		switch c {
		case '!', '#', '$', '%', '&', '\'', '*', '+', '-', '.', '^', '_', '`', '|', '~':
			continue
		default:
			return false
		}
	}
	return true
}

func validateHTTPPath(path string) (*url.URL, error) {
	if !strings.HasPrefix(path, "/") || strings.HasPrefix(path, "//") {
		return nil, errors.New("penbridge: invalid HTTP path")
	}
	if strings.ContainsAny(path, "\r\n\x00") {
		return nil, errors.New("penbridge: HTTP path contains control characters")
	}
	parsed, err := url.ParseRequestURI(path)
	if err != nil {
		return nil, fmt.Errorf("penbridge: invalid HTTP path: %w", err)
	}
	if parsed.Scheme != "" || parsed.Host != "" {
		return nil, errors.New("penbridge: HTTP path must be relative")
	}
	return parsed, nil
}

func parseHeadersJSON(headersJSON string) (http.Header, error) {
	header := make(http.Header)
	trimmed := strings.TrimSpace(headersJSON)
	if trimmed == "" {
		return header, nil
	}
	var raw map[string]string
	if err := json.Unmarshal([]byte(trimmed), &raw); err != nil {
		return nil, fmt.Errorf("penbridge: invalid headers JSON: %w", err)
	}
	for k, v := range raw {
		if !isValidHeaderToken(k) {
			return nil, fmt.Errorf("penbridge: invalid HTTP header name %q", k)
		}
		if _, blocked := forbiddenRequestHeaders[strings.ToLower(k)]; blocked {
			return nil, fmt.Errorf("penbridge: forbidden HTTP header %q", k)
		}
		if strings.ContainsAny(v, "\r\n\x00") {
			return nil, fmt.Errorf("penbridge: HTTP header %q contains control characters", k)
		}
		header.Set(k, v)
	}
	return header, nil
}

func encodeResponseHeaders(header http.Header) (string, error) {
	flat := make(map[string]string, len(header))
	for k, vals := range header {
		if len(vals) == 0 {
			continue
		}
		flat[strings.ToLower(k)] = strings.Join(vals, ", ")
	}
	encoded, err := json.Marshal(flat)
	if err != nil {
		return "", err
	}
	return string(encoded), nil
}

func validateFilePath(path, label string) error {
	if strings.TrimSpace(path) == "" || strings.ContainsAny(path, "\r\n\x00") {
		return fmt.Errorf("penbridge: invalid %s", label)
	}
	return nil
}

func normalizeTimeoutMs(timeoutMs int) (int, error) {
	if timeoutMs == 0 {
		return defaultHTTPTimeoutMs, nil
	}
	if timeoutMs < 1 || timeoutMs > maxHTTPTimeoutMs {
		return 0, fmt.Errorf("penbridge: timeoutMs must be 1..%d", maxHTTPTimeoutMs)
	}
	return timeoutMs, nil
}

// FetchToSink performs a streaming HTTP/1.1 GET or HEAD over a Pen service stream,
// writing 2xx response bodies atomically to sinkPath. timeoutMs is an idle-progress timeout
// that resets whenever bytes arrive instead of cutting off slow active transfers.
func (o *Op) FetchToSink(
	id *mobile.Identity,
	node *mobile.Node,
	service, method, path, headersJSON, sinkPath string,
	maxBytes int64,
	timeoutMs int,
) (*HTTPFetchResult, error) {
	defer o.untagOwner()
	return o.FetchToSinkResume(id, node, service, method, path, headersJSON, sinkPath, maxBytes, timeoutMs, false, false)
}

// FetchToSinkResume performs a streaming HTTP/1.1 GET or HEAD over a Pen service stream with
// idle-progress timeout and optional partial-file retention (`keepPartial`) and HTTP 206 append
// (`appendOn206`) for Range-based resume.
func (o *Op) FetchToSinkResume(
	id *mobile.Identity,
	node *mobile.Node,
	service, method, path, headersJSON, sinkPath string,
	maxBytes int64,
	timeoutMs int,
	keepPartial bool,
	appendOn206 bool,
) (*HTTPFetchResult, error) {
	// An owner tag (Op.SetOwner) lasts until this call returns, on every exit.
	defer o.untagOwner()
	if id == nil || node == nil {
		return nil, errors.New("penbridge: identity and node are required")
	}
	if strings.TrimSpace(service) == "" {
		return nil, errors.New("penbridge: service is required")
	}
	timeout, err := normalizeTimeoutMs(timeoutMs)
	if err != nil {
		return nil, err
	}
	if method == "" {
		method = http.MethodGet
	}
	if method != http.MethodGet && method != http.MethodHead {
		return nil, errors.New("penbridge: fetchToSink method must be GET or HEAD")
	}
	if _, err := validateHTTPPath(path); err != nil {
		return nil, err
	}
	if _, err := parseHeadersJSON(headersJSON); err != nil {
		return nil, err
	}
	if err := validateFilePath(sinkPath, "sinkPath"); err != nil {
		return nil, err
	}
	if maxBytes < 0 || maxBytes > hardMaxResponseBytes {
		return nil, fmt.Errorf("penbridge: maxBytes must be 0..%d", hardMaxResponseBytes)
	}

	idleTimeout := time.Duration(timeout) * time.Millisecond
	v, err := o.runWithIdleTimeout(timeout, int(maxHTTPTransferDuration/time.Millisecond), func(touch func()) openResult {
		// GET and HEAD are idempotent: a reused session that died before answering is retried on a fresh one.
		retry := func(*tunnelConn) bool { return true }
		return tunnelPool.exchange(o, id, node, service, timeout, touch, retry, func(c *tunnelConn) (any, error) {
			ctx, cancel := context.WithTimeout(context.Background(), maxHTTPTransferDuration)
			defer cancel()
			return fetchToSinkOverConn(
				ctx,
				c,
				true,
				node.NodeID(),
				method,
				path,
				headersJSON,
				sinkPath,
				maxBytes,
				idleTimeout,
				touch,
				keepPartial,
				appendOn206,
			)
		})
	})
	if err != nil {
		return nil, err
	}
	return v.(*HTTPFetchResult), nil
}

// UploadFile performs a streaming HTTP/1.1 POST/PUT/PATCH over a Pen service stream,
// reading the request body directly from sourcePath without buffering the entire file in memory.
func (o *Op) UploadFile(
	id *mobile.Identity,
	node *mobile.Node,
	service, method, path, headersJSON, sourcePath string,
	timeoutMs int,
) (*HTTPUploadResult, error) {
	defer o.untagOwner()
	if id == nil || node == nil {
		return nil, errors.New("penbridge: identity and node are required")
	}
	if strings.TrimSpace(service) == "" {
		return nil, errors.New("penbridge: service is required")
	}
	timeout, err := normalizeTimeoutMs(timeoutMs)
	if err != nil {
		return nil, err
	}
	if method == "" {
		method = http.MethodPost
	}
	if method != http.MethodPost && method != http.MethodPut && method != http.MethodPatch {
		return nil, errors.New("penbridge: upload method must be POST, PUT, or PATCH")
	}
	if _, err := validateHTTPPath(path); err != nil {
		return nil, err
	}
	if _, err := parseHeadersJSON(headersJSON); err != nil {
		return nil, err
	}
	if err := validateFilePath(sourcePath, "sourcePath"); err != nil {
		return nil, err
	}
	info, err := os.Stat(sourcePath)
	if err != nil {
		return nil, fmt.Errorf("penbridge: stat upload source: %w", err)
	}
	if !info.Mode().IsRegular() {
		return nil, errors.New("penbridge: upload source must be a regular file")
	}
	if info.Size() > maxUploadRequestBytes {
		return nil, fmt.Errorf("penbridge: upload source exceeds %d bytes", maxUploadRequestBytes)
	}

	v, err := o.run(timeout, func() openResult {
		file, openErr := os.Open(sourcePath)
		if openErr != nil {
			return openResult{err: fmt.Errorf("penbridge: open upload source: %w", openErr)}
		}
		defer file.Close()
		stat, statErr := file.Stat()
		if statErr != nil {
			return openResult{err: fmt.Errorf("penbridge: stat upload source: %w", statErr)}
		}
		if stat.Size() > maxUploadRequestBytes {
			return openResult{err: fmt.Errorf("penbridge: upload source exceeds %d bytes", maxUploadRequestBytes)}
		}
		ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeout)*time.Millisecond)
		defer cancel()
		return tunnelPool.exchange(o, id, node, service, timeout, nil, uploadRetryable, func(c *tunnelConn) (any, error) {
			if _, err := file.Seek(0, io.SeekStart); err != nil {
				return nil, fmt.Errorf("penbridge: rewind upload source: %w", err)
			}
			return uploadOverConn(ctx, c, true, node.NodeID(), method, path, headersJSON, file, stat.Size())
		})
	})
	if err != nil {
		return nil, err
	}
	return v.(*HTTPUploadResult), nil
}

// UploadBytes performs an HTTP/1.1 POST/PUT/PATCH over a Pen service stream with an in-memory byte payload.
func (o *Op) UploadBytes(
	id *mobile.Identity,
	node *mobile.Node,
	service, method, path, headersJSON string,
	payload []byte,
	timeoutMs int,
) (*HTTPUploadResult, error) {
	defer o.untagOwner()
	if id == nil || node == nil {
		return nil, errors.New("penbridge: identity and node are required")
	}
	if strings.TrimSpace(service) == "" {
		return nil, errors.New("penbridge: service is required")
	}
	timeout, err := normalizeTimeoutMs(timeoutMs)
	if err != nil {
		return nil, err
	}
	if method == "" {
		method = http.MethodPost
	}
	if method != http.MethodPost && method != http.MethodPut && method != http.MethodPatch {
		return nil, errors.New("penbridge: upload method must be POST, PUT, or PATCH")
	}
	if _, err := validateHTTPPath(path); err != nil {
		return nil, err
	}
	if _, err := parseHeadersJSON(headersJSON); err != nil {
		return nil, err
	}
	if int64(len(payload)) > maxUploadRequestBytes {
		return nil, fmt.Errorf("penbridge: upload payload exceeds %d bytes", maxUploadRequestBytes)
	}
	bodyCopy := bytes.Clone(payload)

	v, err := o.run(timeout, func() openResult {
		ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeout)*time.Millisecond)
		defer cancel()
		return tunnelPool.exchange(o, id, node, service, timeout, nil, uploadRetryable, func(c *tunnelConn) (any, error) {
			var reader io.Reader
			if len(bodyCopy) > 0 {
				reader = bytes.NewReader(bodyCopy)
			}
			return uploadOverConn(ctx, c, true, node.NodeID(), method, path, headersJSON, reader, int64(len(bodyCopy)))
		})
	})
	if err != nil {
		return nil, err
	}
	return v.(*HTTPUploadResult), nil
}

func watchContextClose(ctx context.Context, closer io.Closer) func() {
	done := make(chan struct{})
	exited := make(chan struct{})
	go func() {
		defer close(exited)
		select {
		case <-ctx.Done():
			_ = closer.Close()
		case <-done:
		}
	}()
	// The stop waits for the watcher, so a connection kept for another request is never closed by an old context.
	return func() {
		close(done)
		<-exited
	}
}

type idleWatchdog struct {
	activity chan struct{}
	done     chan struct{}
	exited   chan struct{}
	timedOut atomic.Bool
	onTouch  func()
}

func startIdleWatchdog(ctx context.Context, closer io.Closer, idleTimeout time.Duration, onTouch func()) *idleWatchdog {
	w := &idleWatchdog{
		activity: make(chan struct{}, 1),
		done:     make(chan struct{}),
		exited:   make(chan struct{}),
		onTouch:  onTouch,
	}
	go func() {
		defer close(w.exited)
		var timer *time.Timer
		var timerC <-chan time.Time
		if idleTimeout > 0 {
			timer = time.NewTimer(idleTimeout)
			defer timer.Stop()
			timerC = timer.C
		}
		for {
			select {
			case <-ctx.Done():
				_ = closer.Close()
				return
			case <-w.done:
				return
			case <-w.activity:
				if timer != nil {
					if !timer.Stop() {
						select {
						case <-timer.C:
						default:
						}
					}
					timer.Reset(idleTimeout)
				}
			case <-timerC:
				w.timedOut.Store(true)
				_ = closer.Close()
				return
			}
		}
	}()
	return w
}

func (w *idleWatchdog) Touch() {
	if w.onTouch != nil {
		w.onTouch()
	}
	select {
	case w.activity <- struct{}{}:
	default:
	}
}

// Stop ends the watchdog and waits for it, so it never closes a connection after the exchange it guarded.
func (w *idleWatchdog) Stop() {
	close(w.done)
	<-w.exited
}

func (w *idleWatchdog) TimedOut() bool {
	return w.timedOut.Load()
}

type progressReader struct {
	r     io.Reader
	touch func()
}

func (p *progressReader) Read(buf []byte) (int, error) {
	n, err := p.r.Read(buf)
	if n > 0 && p.touch != nil {
		p.touch()
	}
	return n, err
}

func isStrongETag(header string) bool {
	trimmed := strings.TrimSpace(header)
	if len(trimmed) < 2 || trimmed[0] != '"' || trimmed[len(trimmed)-1] != '"' {
		return false
	}
	return !strings.ContainsAny(trimmed, "\r\n\x00")
}

func etagSidecarPath(sinkPath string) string {
	return sinkPath + ".etag"
}

func writeETagSidecar(sinkPath, etag string) error {
	dir := filepath.Dir(sinkPath)
	tmp, err := os.CreateTemp(dir, ".pen-etag-*")
	if err != nil {
		return err
	}
	tmpPath := tmp.Name()
	cleanup := true
	defer func() {
		if cleanup {
			_ = tmp.Close()
			_ = os.Remove(tmpPath)
		}
	}()
	if _, err := tmp.WriteString(strings.TrimSpace(etag)); err != nil {
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := os.Rename(tmpPath, etagSidecarPath(sinkPath)); err != nil {
		return err
	}
	cleanup = false
	return nil
}

func readETagSidecar(sinkPath string) (string, bool) {
	raw, err := os.ReadFile(etagSidecarPath(sinkPath))
	if err != nil {
		return "", false
	}
	trimmed := strings.TrimSpace(string(raw))
	if !isStrongETag(trimmed) {
		return "", false
	}
	return trimmed, true
}

func parseContentRangeStart(header string) (int64, bool) {
	trimmed := strings.TrimSpace(header)
	if len(trimmed) < 6 || !strings.EqualFold(trimmed[:6], "bytes ") {
		return 0, false
	}
	rest := strings.TrimSpace(trimmed[6:])
	slash := strings.IndexByte(rest, '/')
	if slash <= 0 {
		return 0, false
	}
	span := strings.TrimSpace(rest[:slash])
	dash := strings.IndexByte(span, '-')
	if dash <= 0 {
		return 0, false
	}
	start, err := strconv.ParseInt(strings.TrimSpace(span[:dash]), 10, 64)
	if err != nil || start < 0 {
		return 0, false
	}
	return start, true
}

func fetchToSinkOverStream(
	ctx context.Context,
	stream io.ReadWriteCloser,
	host, method, path, headersJSON, sinkPath string,
	maxBytes int64,
) (*HTTPFetchResult, error) {
	return fetchToSinkOverStreamCore(ctx, stream, host, method, path, headersJSON, sinkPath, maxBytes, 0, nil, false, false)
}

func fetchToSinkOverStreamWithIdle(
	ctx context.Context,
	stream io.ReadWriteCloser,
	host, method, path, headersJSON, sinkPath string,
	maxBytes int64,
	idleTimeout time.Duration,
	keepPartial bool,
	appendOn206 bool,
) (*HTTPFetchResult, error) {
	return fetchToSinkOverStreamCore(ctx, stream, host, method, path, headersJSON, sinkPath, maxBytes, idleTimeout, nil, keepPartial, appendOn206)
}

func fetchToSinkOverStreamCore(
	ctx context.Context,
	stream io.ReadWriteCloser,
	host, method, path, headersJSON, sinkPath string,
	maxBytes int64,
	idleTimeout time.Duration,
	onTouch func(),
	keepPartial bool,
	appendOn206 bool,
) (*HTTPFetchResult, error) {
	c := newTunnelConn(stream)
	defer c.Close()
	c.begin()
	return fetchToSinkOverConn(ctx, c, false, host, method, path, headersJSON, sinkPath, maxBytes, idleTimeout, onTouch, keepPartial, appendOn206)
}

// eofTracker records that a response body was read to its end, the condition for keeping its connection.
type eofTracker struct {
	r   io.Reader
	eof bool
}

func (t *eofTracker) Read(p []byte) (int, error) {
	n, err := t.r.Read(p)
	if errors.Is(err, io.EOF) {
		t.eof = true
	}
	return n, err
}

// fetchToSinkOverConn runs one GET or HEAD exchange on c. With keepAlive the request asks to keep the connection, and
// c.reusable is set when the exchange succeeded and left c ready for the next request (the whole response read, the
// host not closing). On any other outcome c is closed before the response body is released, so an unread body is never
// drained.
func fetchToSinkOverConn(
	ctx context.Context,
	c *tunnelConn,
	keepAlive bool,
	host, method, path, headersJSON, sinkPath string,
	maxBytes int64,
	idleTimeout time.Duration,
	onTouch func(),
	keepPartial bool,
	appendOn206 bool,
) (result *HTTPFetchResult, retErr error) {
	defer func() {
		if !c.reusable {
			_ = c.Close()
		}
	}()
	if method == "" {
		method = http.MethodGet
	}
	if method != http.MethodGet && method != http.MethodHead {
		return nil, errors.New("penbridge: fetchToSink method must be GET or HEAD")
	}
	parsed, err := validateHTTPPath(path)
	if err != nil {
		return nil, err
	}
	headers, err := parseHeadersJSON(headersJSON)
	if err != nil {
		return nil, err
	}
	if err := validateFilePath(sinkPath, "sinkPath"); err != nil {
		return nil, err
	}
	limit := maxBytes
	if limit == 0 {
		limit = defaultMaxResponseBytes
	}
	if limit < 1 || limit > hardMaxResponseBytes {
		return nil, fmt.Errorf("penbridge: maxBytes must be 0..%d", hardMaxResponseBytes)
	}

	watchdog := startIdleWatchdog(ctx, c, idleTimeout, onTouch)
	defer func() {
		watchdog.Stop()
		if watchdog.TimedOut() {
			c.timedOut = true
		}
	}()

	req := &http.Request{
		Method:     method,
		URL:        parsed,
		Proto:      "HTTP/1.1",
		ProtoMajor: 1,
		ProtoMinor: 1,
		Host:       host,
		Header:     headers,
		Body:       http.NoBody,
		Close:      !keepAlive,
	}
	if err := c.startRequest(); err != nil {
		return nil, err
	}
	if err := req.Write(c); err != nil {
		c.writeFailed = true
		if watchdog.TimedOut() {
			return nil, errors.New("penbridge: http fetch idle timeout")
		}
		if ctxErr := ctx.Err(); ctxErr != nil {
			return nil, fmt.Errorf("penbridge: http fetch cancelled: %w", ctxErr)
		}
		return nil, fmt.Errorf("penbridge: http fetch request: %w", err)
	}
	if err := c.awaitResponse(); err != nil {
		return nil, err
	}
	resp, err := http.ReadResponse(c.br, req)
	if err != nil {
		if watchdog.TimedOut() {
			return nil, errors.New("penbridge: http fetch idle timeout")
		}
		if ctxErr := ctx.Err(); ctxErr != nil {
			return nil, fmt.Errorf("penbridge: http fetch cancelled: %w", ctxErr)
		}
		return nil, fmt.Errorf("penbridge: http fetch response: %w", err)
	}
	body := &eofTracker{r: resp.Body}
	defer func() {
		// Decide before the body is released: a kept connection needs the whole body read; any other is closed first so
		// releasing the body never drains it.
		if retErr == nil && keepAlive && keepAfter(method, resp) && body.eof && !watchdog.TimedOut() && ctx.Err() == nil {
			c.reusable = true
		} else {
			c.reusable = false
			_ = c.Close()
		}
		_ = resp.Body.Close()
	}()
	watchdog.Touch()

	respHeadersJSON, err := encodeResponseHeaders(resp.Header)
	if err != nil {
		return nil, fmt.Errorf("penbridge: encode response headers: %w", err)
	}
	contentType := resp.Header.Get("Content-Type")

	// HEAD requests never carry a response body.
	if method == http.MethodHead {
		_, _ = io.CopyN(io.Discard, body, maxErrorResponseBytes)
		return &HTTPFetchResult{
			status:       resp.StatusCode,
			headersJSON:  respHeadersJSON,
			contentType:  contentType,
			bytesWritten: 0,
		}, nil
	}

	// Preserve bounded 4xx/5xx GET error bodies (up to 64 KiB) atomically in sinkPath so
	// callers (like penAwareFetch) can surface structured error responses. Callers caching
	// media assets must check status and clean up sinkPath on non-2xx.
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		errLimit := int64(maxErrorResponseBytes)
		if limit < errLimit {
			errLimit = limit
		}
		errBody, readErr := io.ReadAll(io.LimitReader(&progressReader{r: body, touch: watchdog.Touch}, errLimit))
		if readErr != nil && !errors.Is(readErr, io.EOF) {
			if watchdog.TimedOut() {
				return nil, errors.New("penbridge: http fetch idle timeout")
			}
			if ctxErr := ctx.Err(); ctxErr != nil {
				return nil, fmt.Errorf("penbridge: http fetch cancelled: %w", ctxErr)
			}
			return nil, fmt.Errorf("penbridge: http fetch error body: %w", readErr)
		}
		if len(errBody) == 0 || appendOn206 {
			return &HTTPFetchResult{
				status:       resp.StatusCode,
				headersJSON:  respHeadersJSON,
				contentType:  contentType,
				bytesWritten: 0,
			}, nil
		}
		dir := filepath.Dir(sinkPath)
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return nil, fmt.Errorf("penbridge: create sink directory: %w", err)
		}
		tmp, err := os.CreateTemp(dir, ".pen-fetch-*")
		if err != nil {
			return nil, fmt.Errorf("penbridge: create sink temp file: %w", err)
		}
		tmpPath := tmp.Name()
		cleanupTmp := true
		defer func() {
			if cleanupTmp {
				_ = tmp.Close()
				_ = os.Remove(tmpPath)
			}
		}()
		if _, err := tmp.Write(errBody); err != nil {
			return nil, fmt.Errorf("penbridge: write error sink temp file: %w", err)
		}
		if err := tmp.Close(); err != nil {
			return nil, fmt.Errorf("penbridge: close sink temp file: %w", err)
		}
		if err := os.Rename(tmpPath, sinkPath); err != nil {
			return nil, fmt.Errorf("penbridge: commit sink file: %w", err)
		}
		cleanupTmp = false
		return &HTTPFetchResult{
			status:       resp.StatusCode,
			headersJSON:  respHeadersJSON,
			contentType:  contentType,
			bytesWritten: int64(len(errBody)),
		}, nil
	}

	dir := filepath.Dir(sinkPath)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return nil, fmt.Errorf("penbridge: create sink directory: %w", err)
	}

	bodyReader := &progressReader{r: body, touch: watchdog.Touch}

	if appendOn206 && resp.StatusCode == http.StatusPartialContent {
		var existingSize int64
		if info, statErr := os.Stat(sinkPath); statErr == nil {
			existingSize = info.Size()
		} else if !errors.Is(statErr, os.ErrNotExist) {
			return nil, fmt.Errorf("penbridge: stat resume sink: %w", statErr)
		}
		respETag := strings.TrimSpace(resp.Header.Get("ETag"))
		savedETag, hasSavedETag := readETagSidecar(sinkPath)
		if !hasSavedETag || !isStrongETag(respETag) || respETag != savedETag {
			_ = os.Remove(sinkPath)
			_ = os.Remove(etagSidecarPath(sinkPath))
			return nil, errors.New("penbridge: resume validator mismatch")
		}
		rangeStart, ok := parseContentRangeStart(resp.Header.Get("Content-Range"))
		if !ok || rangeStart != existingSize {
			return nil, fmt.Errorf("penbridge: content-range offset mismatch (got %q, sink size %d)", resp.Header.Get("Content-Range"), existingSize)
		}
		remainingLimit := limit - existingSize
		if remainingLimit < 0 {
			return nil, fmt.Errorf("penbridge: response exceeds maxBytes limit (%d)", limit)
		}
		file, openErr := os.OpenFile(sinkPath, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
		if openErr != nil {
			return nil, fmt.Errorf("penbridge: open resume sink file: %w", openErr)
		}
		written, copyErr := io.CopyN(file, bodyReader, remainingLimit+1)
		closeErr := file.Close()
		if copyErr != nil && !errors.Is(copyErr, io.EOF) {
			if watchdog.TimedOut() {
				return nil, errors.New("penbridge: http fetch idle timeout")
			}
			if ctxErr := ctx.Err(); ctxErr != nil {
				return nil, fmt.Errorf("penbridge: http fetch cancelled: %w", ctxErr)
			}
			return nil, fmt.Errorf("penbridge: http fetch body: %w", copyErr)
		}
		if written > remainingLimit {
			_ = os.Truncate(sinkPath, existingSize)
			return nil, fmt.Errorf("penbridge: response exceeds maxBytes limit (%d)", limit)
		}
		if closeErr != nil {
			return nil, fmt.Errorf("penbridge: close resume sink file: %w", closeErr)
		}
		return &HTTPFetchResult{
			status:       resp.StatusCode,
			headersJSON:  respHeadersJSON,
			contentType:  contentType,
			bytesWritten: written,
		}, nil
	}

	tmp, err := os.CreateTemp(dir, ".pen-fetch-*")
	if err != nil {
		return nil, fmt.Errorf("penbridge: create sink temp file: %w", err)
	}
	tmpPath := tmp.Name()
	cleanupTmp := true
	defer func() {
		if cleanupTmp {
			_ = tmp.Close()
			_ = os.Remove(tmpPath)
		}
	}()

	written, copyErr := io.CopyN(tmp, bodyReader, limit+1)
	if copyErr != nil && !errors.Is(copyErr, io.EOF) {
		respETag := strings.TrimSpace(resp.Header.Get("ETag"))
		if keepPartial && written > 0 && written <= limit && isStrongETag(respETag) {
			if closeErr := tmp.Close(); closeErr == nil {
				if renameErr := os.Rename(tmpPath, sinkPath); renameErr == nil {
					cleanupTmp = false
					if err := writeETagSidecar(sinkPath, respETag); err != nil {
						_ = os.Remove(sinkPath)
						_ = os.Remove(etagSidecarPath(sinkPath))
					}
				}
			}
		} else if keepPartial {
			_ = os.Remove(sinkPath)
			_ = os.Remove(etagSidecarPath(sinkPath))
		}
		if watchdog.TimedOut() {
			return nil, errors.New("penbridge: http fetch idle timeout")
		}
		if ctxErr := ctx.Err(); ctxErr != nil {
			return nil, fmt.Errorf("penbridge: http fetch cancelled: %w", ctxErr)
		}
		return nil, fmt.Errorf("penbridge: http fetch body: %w", copyErr)
	}
	if written > limit {
		return nil, fmt.Errorf("penbridge: response exceeds maxBytes limit (%d)", limit)
	}
	if err := tmp.Close(); err != nil {
		return nil, fmt.Errorf("penbridge: close sink temp file: %w", err)
	}
	if err := os.Rename(tmpPath, sinkPath); err != nil {
		return nil, fmt.Errorf("penbridge: commit sink file: %w", err)
	}
	_ = os.Remove(etagSidecarPath(sinkPath))
	cleanupTmp = false

	return &HTTPFetchResult{
		status:       resp.StatusCode,
		headersJSON:  respHeadersJSON,
		contentType:  contentType,
		bytesWritten: written,
	}, nil
}

func uploadStreamOverStream(
	ctx context.Context,
	stream io.ReadWriteCloser,
	host, method, path, headersJSON string,
	body io.Reader,
	contentLength int64,
) (*HTTPUploadResult, error) {
	c := newTunnelConn(stream)
	defer c.Close()
	c.begin()
	return uploadOverConn(ctx, c, false, host, method, path, headersJSON, body, contentLength)
}

// uploadRetryable: once an upload's write was attempted it is never repeated. A host that saw part of a request may
// already have acted on it, and a Pen stream does not report how much of a failed write it took. An upload still moves
// to a fresh session when the idle watch showed the session dead before any write (tunnelConn.notSent).
func uploadRetryable(*tunnelConn) bool { return false }

// keepAfter reports whether a connection may carry another request after resp (GOAT 1 penFetch.ts H40-H41): a body
// delimited by its length or by chunks, and no close asked. HEAD, 204 and 304 carry no delimiter, so a stray body after
// them could not be told from the next response: the connection ends, as in GOAT 1.
func keepAfter(method string, resp *http.Response) bool {
	if resp.Close || method == http.MethodHead || resp.StatusCode == http.StatusNoContent || resp.StatusCode == http.StatusNotModified {
		return false
	}
	return resp.ContentLength >= 0 || (len(resp.TransferEncoding) > 0 && resp.TransferEncoding[0] == "chunked")
}

// uploadOverConn runs one POST/PUT/PATCH exchange on c; keepAlive and c.reusable work as in fetchToSinkOverConn.
func uploadOverConn(
	ctx context.Context,
	c *tunnelConn,
	keepAlive bool,
	host, method, path, headersJSON string,
	body io.Reader,
	contentLength int64,
) (result *HTTPUploadResult, retErr error) {
	defer func() {
		if !c.reusable {
			_ = c.Close()
		}
	}()
	if method == "" {
		method = http.MethodPost
	}
	if method != http.MethodPost && method != http.MethodPut && method != http.MethodPatch {
		return nil, errors.New("penbridge: upload method must be POST, PUT, or PATCH")
	}
	parsed, err := validateHTTPPath(path)
	if err != nil {
		return nil, err
	}
	headers, err := parseHeadersJSON(headersJSON)
	if err != nil {
		return nil, err
	}
	if contentLength < 0 || contentLength > maxUploadRequestBytes {
		return nil, fmt.Errorf("penbridge: upload body exceeds %d bytes", maxUploadRequestBytes)
	}

	stopWatch := watchContextClose(ctx, c)
	defer func() {
		stopWatch()
		if ctx.Err() != nil {
			c.timedOut = true
		}
	}()

	var reqBody io.ReadCloser = http.NoBody
	if body != nil && contentLength > 0 {
		reqBody = io.NopCloser(io.LimitReader(body, contentLength))
	}
	req := &http.Request{
		Method:        method,
		URL:           parsed,
		Proto:         "HTTP/1.1",
		ProtoMajor:    1,
		ProtoMinor:    1,
		Host:          host,
		Header:        headers,
		Body:          reqBody,
		ContentLength: contentLength,
		Close:         !keepAlive,
	}
	if err := c.startRequest(); err != nil {
		return nil, err
	}
	if err := req.Write(c); err != nil {
		c.writeFailed = true
		if ctxErr := ctx.Err(); ctxErr != nil {
			return nil, fmt.Errorf("penbridge: http upload cancelled: %w", ctxErr)
		}
		return nil, fmt.Errorf("penbridge: http upload request: %w", err)
	}
	if err := c.awaitResponse(); err != nil {
		return nil, err
	}
	resp, err := http.ReadResponse(c.br, req)
	if err != nil {
		if ctxErr := ctx.Err(); ctxErr != nil {
			return nil, fmt.Errorf("penbridge: http upload cancelled: %w", ctxErr)
		}
		return nil, fmt.Errorf("penbridge: http upload response: %w", err)
	}
	respBody := &eofTracker{r: resp.Body}
	defer func() {
		if retErr == nil && keepAlive && keepAfter(method, resp) && respBody.eof && ctx.Err() == nil {
			c.reusable = true
		} else {
			c.reusable = false
			_ = c.Close()
		}
		_ = resp.Body.Close()
	}()

	respHeadersJSON, err := encodeResponseHeaders(resp.Header)
	if err != nil {
		return nil, fmt.Errorf("penbridge: encode response headers: %w", err)
	}
	data, err := io.ReadAll(io.LimitReader(respBody, maxUploadResponseBytes+1))
	if err != nil {
		if ctxErr := ctx.Err(); ctxErr != nil {
			return nil, fmt.Errorf("penbridge: http upload cancelled: %w", ctxErr)
		}
		return nil, fmt.Errorf("penbridge: http upload response body: %w", err)
	}
	if int64(len(data)) > maxUploadResponseBytes {
		return nil, fmt.Errorf("penbridge: upload response exceeds %d bytes", maxUploadResponseBytes)
	}
	return &HTTPUploadResult{
		status:      resp.StatusCode,
		headersJSON: respHeadersJSON,
		contentType: resp.Header.Get("Content-Type"),
		body:        string(bytes.Clone(data)),
	}, nil
}
