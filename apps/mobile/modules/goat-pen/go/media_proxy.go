package penbridge

import (
	"bufio"
	"container/list"
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/url"
	"path"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

const (
	maxProxyRoutes          = 64
	maxProxyStreams         = 2
	proxyStreamChunkBytes   = 32 * 1024
	defaultProxyDialTimeout = 20 * time.Second
	defaultProxyIdleTimeout = 30 * time.Second
	maxProxyStreamDuration  = 30 * time.Minute
	maxProxyFileNameChars   = 64
)

type proxyDialFunc func(ctx context.Context, id *mobile.Identity, node *mobile.Node, service string, dialTimeout time.Duration) (io.ReadWriteCloser, error)

type proxyRoute struct {
	routeID   string
	dedupKey  string
	fileName  string
	id        *mobile.Identity
	node      *mobile.Node
	service   string
	reqPath   string
	parsedURL *url.URL
	elem      *list.Element
}

// proxyRouteTarget is a copy of a route's upstream fields, taken under MediaProxy.mu. A request
// works only from this copy because RegisterRoute may refresh the route's identity and node while
// the request is dialing or streaming.
type proxyRouteTarget struct {
	id        *mobile.Identity
	node      *mobile.Node
	service   string
	parsedURL url.URL
}

// MediaProxy is a loopback-only HTTP/1.1 Range proxy that streams Pen asset routes
// (`GET`/`HEAD` + `Range`) directly to native video players (`AVPlayer` / `ExoPlayer`) so
// playback starts as soon as the first bytes arrive instead of waiting for a full download.
type MediaProxy struct {
	token       string
	baseURL     string
	listener    net.Listener
	server      *http.Server
	dial        proxyDialFunc
	dialTimeout time.Duration
	idleTimeout time.Duration
	sem         chan struct{}

	ctx    context.Context
	cancel context.CancelFunc

	mu         sync.Mutex
	closed     bool
	byID       map[string]*proxyRoute
	byDedupKey map[string]*proxyRoute
	lru        *list.List

	closeOnce sync.Once
	closeErr  error
}

// NewMediaProxy starts a loopback-only HTTP proxy bound to 127.0.0.1:0 with a fresh random
// per-session capability token.
func NewMediaProxy() (*MediaProxy, error) {
	return newMediaProxyWithDialer(defaultProxyDial, defaultProxyDialTimeout, defaultProxyIdleTimeout)
}

type mediaRequest struct{ ctx context.Context }

func (r mediaRequest) Canceled() bool { return r.ctx.Err() != nil }

func defaultProxyDial(ctx context.Context, id *mobile.Identity, node *mobile.Node, service string, dialTimeout time.Duration) (io.ReadWriteCloser, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	timeoutMs := int(dialTimeout / time.Millisecond)
	if timeoutMs <= 0 {
		timeoutMs = int(defaultProxyDialTimeout / time.Millisecond)
	}
	type dialResult struct {
		stream *mobile.Stream
		err    error
	}
	attempt := mobile.NewDialAttempt(mediaRequest{ctx})
	defer attempt.Close()
	ch := make(chan dialResult)
	go func() {
		tunnelPool.closeIdleForNode(id, node)
		s, err := observedDial(id, node, func() (*mobile.Stream, error) {
			s, err := attempt.Dial(id, node, service, timeoutMs)
			if err == nil && ctx.Err() != nil {
				_ = s.Close()
				return nil, ctx.Err()
			}
			return s, err
		})
		select {
		case ch <- dialResult{stream: s, err: err}:
		case <-ctx.Done():
			if s != nil {
				_ = s.Close()
			}
		}
	}()
	select {
	case r := <-ch:
		if err := ctx.Err(); err != nil {
			if r.stream != nil {
				go r.stream.Close()
			}
			return nil, err
		}
		if r.err != nil {
			return nil, classifyOpen(r.err)
		}
		return &streamIO{stream: r.stream}, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func randomURLToken(numBytes int) (string, error) {
	buf := make([]byte, numBytes)
	if _, err := rand.Read(buf); err != nil {
		return "", err
	}
	return base64.RawURLEncoding.EncodeToString(buf), nil
}

func sanitizeProxyFileName(rawPath string) string {
	trimmed := rawPath
	if idx := strings.IndexAny(trimmed, "?#"); idx >= 0 {
		trimmed = trimmed[:idx]
	}
	base := path.Base(trimmed)
	if base == "" || base == "." || base == "/" || base == ".." {
		return "media"
	}
	var b strings.Builder
	b.Grow(len(base))
	for i := 0; i < len(base) && b.Len() < maxProxyFileNameChars; i++ {
		c := base[i]
		if (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-' {
			b.WriteByte(c)
		}
	}
	cleaned := strings.Trim(b.String(), ".")
	if cleaned == "" || strings.Contains(cleaned, "..") {
		return "media"
	}
	return cleaned
}

func newMediaProxyWithDialer(dial proxyDialFunc, dialTimeout, idleTimeout time.Duration) (*MediaProxy, error) {
	token, err := randomURLToken(32)
	if err != nil {
		return nil, fmt.Errorf("penbridge: media proxy token: %w", err)
	}
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		return nil, fmt.Errorf("penbridge: media proxy listen: %w", err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	p := &MediaProxy{
		token:       token,
		baseURL:     "http://" + ln.Addr().String(),
		listener:    ln,
		dial:        dial,
		dialTimeout: dialTimeout,
		idleTimeout: idleTimeout,
		sem:         make(chan struct{}, maxProxyStreams),
		ctx:         ctx,
		cancel:      cancel,
		byID:        make(map[string]*proxyRoute),
		byDedupKey:  make(map[string]*proxyRoute),
		lru:         list.New(),
	}
	p.server = &http.Server{
		Handler:           http.HandlerFunc(p.serveHTTP),
		ReadHeaderTimeout: 10 * time.Second,
		ErrorLog:          log.New(io.Discard, "", 0),
	}
	go func() {
		_ = p.server.Serve(ln)
	}()
	return p, nil
}

// BaseURL returns the loopback base URL (e.g. "http://127.0.0.1:54321").
func (p *MediaProxy) BaseURL() string {
	return p.baseURL
}

func (p *MediaProxy) routeURL(r *proxyRoute) string {
	return fmt.Sprintf("%s/m/%s/%s/%s", p.baseURL, p.token, r.routeID, r.fileName)
}

// RegisterRoute registers (or refreshes) a Pen asset route and returns its loopback HTTP URL.
func (p *MediaProxy) RegisterRoute(id *mobile.Identity, node *mobile.Node, service, reqPath string) (string, error) {
	if id == nil || node == nil {
		return "", errors.New("penbridge: identity and node are required")
	}
	if strings.TrimSpace(service) == "" {
		return "", errors.New("penbridge: service is required")
	}
	parsed, err := validateHTTPPath(reqPath)
	if err != nil {
		return "", err
	}
	dedupKey := node.NodeID() + "\x00" + service + "\x00" + reqPath
	fileName := sanitizeProxyFileName(parsed.Path)

	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed {
		return "", errors.New("penbridge: media proxy closed")
	}
	if existing, ok := p.byDedupKey[dedupKey]; ok {
		existing.id = id
		existing.node = node
		p.lru.MoveToFront(existing.elem)
		return p.routeURL(existing), nil
	}
	routeID, err := randomURLToken(16)
	if err != nil {
		return "", fmt.Errorf("penbridge: route id: %w", err)
	}
	if len(p.byID) >= maxProxyRoutes {
		if oldest := p.lru.Back(); oldest != nil {
			oldRoute := oldest.Value.(*proxyRoute)
			p.lru.Remove(oldest)
			delete(p.byID, oldRoute.routeID)
			delete(p.byDedupKey, oldRoute.dedupKey)
		}
	}
	r := &proxyRoute{
		routeID:   routeID,
		dedupKey:  dedupKey,
		fileName:  fileName,
		id:        id,
		node:      node,
		service:   service,
		reqPath:   reqPath,
		parsedURL: parsed,
	}
	r.elem = p.lru.PushFront(r)
	p.byID[routeID] = r
	p.byDedupKey[dedupKey] = r
	return p.routeURL(r), nil
}

// UnregisterRoute removes a previously registered route URL.
func (p *MediaProxy) UnregisterRoute(routeURL string) {
	parsed, err := url.Parse(routeURL)
	if err != nil {
		return
	}
	parts := strings.Split(strings.TrimPrefix(parsed.Path, "/"), "/")
	if len(parts) != 4 || parts[0] != "m" {
		return
	}
	if subtle.ConstantTimeCompare([]byte(parts[1]), []byte(p.token)) != 1 {
		return
	}
	routeID := parts[2]
	p.mu.Lock()
	defer p.mu.Unlock()
	if r, ok := p.byID[routeID]; ok {
		p.lru.Remove(r.elem)
		delete(p.byID, routeID)
		delete(p.byDedupKey, r.dedupKey)
	}
}

// Close shuts down the loopback proxy server and cancels all active upstream Pen streams.
func (p *MediaProxy) Close() error {
	p.closeOnce.Do(func() {
		p.mu.Lock()
		p.closed = true
		p.byID = make(map[string]*proxyRoute)
		p.byDedupKey = make(map[string]*proxyRoute)
		p.lru.Init()
		p.mu.Unlock()
		p.cancel()
		p.closeErr = p.server.Close()
	})
	return p.closeErr
}

func (p *MediaProxy) lookupRoute(urlPath string) (proxyRouteTarget, bool) {
	parts := strings.Split(strings.TrimPrefix(urlPath, "/"), "/")
	if len(parts) != 4 || parts[0] != "m" {
		return proxyRouteTarget{}, false
	}
	if subtle.ConstantTimeCompare([]byte(parts[1]), []byte(p.token)) != 1 {
		return proxyRouteTarget{}, false
	}
	routeID := parts[2]
	p.mu.Lock()
	defer p.mu.Unlock()
	r, ok := p.byID[routeID]
	if !ok {
		return proxyRouteTarget{}, false
	}
	p.lru.MoveToFront(r.elem)
	return proxyRouteTarget{
		id:        r.id,
		node:      r.node,
		service:   r.service,
		parsedURL: *r.parsedURL,
	}, true
}

var allowedProxyResponseHeaders = []string{
	"Content-Type",
	"Content-Length",
	"Content-Range",
	"Accept-Ranges",
	"Cache-Control",
	"X-Content-Type-Options",
	"ETag",
	"Last-Modified",
}

func (p *MediaProxy) serveHTTP(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		w.Header().Set("Allow", "GET, HEAD")
		http.Error(w, "Method Not Allowed", http.StatusMethodNotAllowed)
		return
	}
	route, ok := p.lookupRoute(r.URL.Path)
	if !ok {
		http.NotFound(w, r)
		return
	}

	reqCtx, cancel := context.WithTimeout(r.Context(), maxProxyStreamDuration)
	defer cancel()
	stopProxyCancel := context.AfterFunc(p.ctx, cancel)
	defer stopProxyCancel()

	select {
	case p.sem <- struct{}{}:
		defer func() { <-p.sem }()
	case <-reqCtx.Done():
		return
	}

	stream, err := p.dial(reqCtx, route.id, route.node, route.service, p.dialTimeout)
	if err != nil {
		if reqCtx.Err() != nil {
			return
		}
		http.Error(w, "Bad Gateway", http.StatusBadGateway)
		return
	}
	defer stream.Close()

	watchdog := startIdleWatchdog(reqCtx, stream, p.idleTimeout, nil)
	defer watchdog.Stop()

	upHeaders := make(http.Header)
	if rng := r.Header.Get("Range"); rng != "" && !strings.ContainsAny(rng, "\r\n\x00") {
		upHeaders.Set("Range", rng)
	}
	if ifRange := r.Header.Get("If-Range"); ifRange != "" && !strings.ContainsAny(ifRange, "\r\n\x00") {
		upHeaders.Set("If-Range", ifRange)
	}

	upReq := &http.Request{
		Method:     r.Method,
		URL:        &route.parsedURL,
		Proto:      "HTTP/1.1",
		ProtoMajor: 1,
		ProtoMinor: 1,
		Host:       route.node.NodeID(),
		Header:     upHeaders,
		Body:       http.NoBody,
		Close:      true,
	}
	if err := upReq.Write(stream); err != nil {
		if reqCtx.Err() != nil {
			return
		}
		http.Error(w, "Bad Gateway", http.StatusBadGateway)
		return
	}

	resp, err := http.ReadResponse(bufio.NewReader(stream), upReq)
	if err != nil {
		if reqCtx.Err() != nil {
			return
		}
		if watchdog.TimedOut() {
			http.Error(w, "Gateway Timeout", http.StatusGatewayTimeout)
			return
		}
		http.Error(w, "Bad Gateway", http.StatusBadGateway)
		return
	}
	defer resp.Body.Close()
	watchdog.Touch()

	dstHeaders := w.Header()
	for _, key := range allowedProxyResponseHeaders {
		if val := resp.Header.Get(key); val != "" {
			dstHeaders.Set(key, val)
		}
	}
	w.WriteHeader(resp.StatusCode)

	if r.Method == http.MethodHead {
		return
	}

	flusher, canFlush := w.(http.Flusher)
	if canFlush {
		flusher.Flush()
	}

	reader := &progressReader{r: resp.Body, touch: watchdog.Touch}
	buf := make([]byte, proxyStreamChunkBytes)
	for {
		n, readErr := reader.Read(buf)
		if n > 0 {
			if _, writeErr := w.Write(buf[:n]); writeErr != nil {
				return
			}
			if canFlush {
				flusher.Flush()
			}
		}
		if readErr != nil {
			return
		}
	}
}
