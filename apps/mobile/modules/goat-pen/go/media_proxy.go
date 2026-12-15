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
	"strconv"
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
	// The owner generation the route was registered with (nil: an untagged route, such as a self-paired key's).
	owner    *penOwner
	ownerGen int64
}

func (r *proxyRoute) retired() bool { return r.owner != nil && !r.owner.current(r.ownerGen) }

// proxyStream is one request being served (waiting for a stream slot, dialing or streaming), enrolled under
// MediaProxy.mu so that retiring its owner can cancel it.
type proxyStream struct {
	owner    *penOwner
	ownerGen int64
	cancel   context.CancelFunc
	stopped  bool
}

// mediaProxies holds every proxy from its creation (before it is returned) until Close, for SweepPenOwner. Lock order:
// mediaProxies.mu is released before any MediaProxy.mu is taken.
var mediaProxies = struct {
	mu   sync.Mutex
	live map[*MediaProxy]struct{}
}{live: map[*MediaProxy]struct{}{}}

// proxyRouteTarget is a copy of a route's upstream fields, taken under MediaProxy.mu. A request
// works only from this copy because RegisterRoute may refresh the route's identity and node while
// the request is dialing or streaming.
type proxyRouteTarget struct {
	id        *mobile.Identity
	node      *mobile.Node
	service   string
	parsedURL url.URL
	owner     *penOwner
	ownerGen  int64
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
	streams    map[*proxyStream]struct{}

	closeOnce sync.Once
	closeErr  error
}

// NewMediaProxy starts a loopback-only HTTP proxy bound to 127.0.0.1:0 with a fresh random
// per-session capability token.
func NewMediaProxy() (*MediaProxy, error) {
	return newMediaProxyWithDialer(defaultProxyDial, defaultProxyDialTimeout, defaultProxyIdleTimeout)
}

// mediaRequest is a proxy dial's cancellation: the request's context or its owner generation's retirement.
type mediaRequest struct {
	ctx   context.Context
	fence ownerDialFence
}

func (r mediaRequest) Canceled() bool { return r.ctx.Err() != nil || r.fence.Canceled() }

type ownerDialFenceKey struct{}

// withOwnerDialFence carries a route's owner generation to its dial.
func withOwnerDialFence(ctx context.Context, f ownerDialFence) context.Context {
	if f.owner == nil {
		return ctx
	}
	return context.WithValue(ctx, ownerDialFenceKey{}, f)
}

func ownerDialFenceFrom(ctx context.Context) ownerDialFence {
	f, _ := ctx.Value(ownerDialFenceKey{}).(ownerDialFence)
	return f
}

func defaultProxyDial(ctx context.Context, id *mobile.Identity, node *mobile.Node, service string, dialTimeout time.Duration) (io.ReadWriteCloser, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	fence := ownerDialFenceFrom(ctx)
	if fence.Canceled() {
		return nil, errOwnerRetired
	}
	timeoutMs := int(dialTimeout / time.Millisecond)
	if timeoutMs <= 0 {
		timeoutMs = int(defaultProxyDialTimeout / time.Millisecond)
	}
	type dialResult struct {
		stream *mobile.Stream
		err    error
	}
	attempt := mobile.NewDialAttempt(mediaRequest{ctx: ctx, fence: fence})
	defer attempt.Close()
	ch := make(chan dialResult)
	go func() {
		tunnelPool.closeIdleForNode(id, node)
		err := ctx.Err()
		if err == nil && fence.Canceled() {
			err = errOwnerRetired
		}
		if err != nil {
			// Cancelled (a retired owner, a closed player) while idle sessions closed: never start the dial.
			select {
			case ch <- dialResult{err: err}:
			case <-ctx.Done():
			}
			return
		}
		s, err := observedDial(id, node, func() (*mobile.Stream, error) {
			// The last check before the network: a retired owner generation's dial never starts.
			if fence.Canceled() {
				return nil, errOwnerRetired
			}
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
		if errors.Is(r.err, errOwnerRetired) {
			return nil, r.err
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
		streams:     make(map[*proxyStream]struct{}),
	}
	p.server = &http.Server{
		Handler:           http.HandlerFunc(p.serveHTTP),
		ReadHeaderTimeout: 10 * time.Second,
		ErrorLog:          log.New(io.Discard, "", 0),
	}
	mediaProxies.mu.Lock()
	mediaProxies.live[p] = struct{}{}
	mediaProxies.mu.Unlock()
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

// RegisterRoute registers (or refreshes) a Pen asset route and returns its loopback HTTP URL. Every phone identity has
// its own URL for a path; a refresh is for the same identity, node key, service and path.
func (p *MediaProxy) RegisterRoute(id *mobile.Identity, node *mobile.Node, service, reqPath string) (string, error) {
	return p.registerRoute(id, node, service, reqPath, nil, 0)
}

// RegisterOwnedRoute is RegisterRoute for a phone key tagged with owner's generation gen (PenOwnerGeneration, read
// before the key was read). It is refused when gen is not current, and SweepPenOwner removes the route when the owner
// is retired. An owned route never shares a URL with an untagged one or with another generation's.
func (p *MediaProxy) RegisterOwnedRoute(id *mobile.Identity, node *mobile.Node, service, reqPath, owner string, gen int64) (string, error) {
	po := lookupPenOwner(owner, false)
	if po == nil || gen < 1 {
		return "", errOwnerRetired
	}
	return p.registerRoute(id, node, service, reqPath, po, gen)
}

func (p *MediaProxy) registerRoute(id *mobile.Identity, node *mobile.Node, service, reqPath string, owner *penOwner, ownerGen int64) (string, error) {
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
	ownerName := ""
	if owner != nil {
		ownerName = owner.name
	}
	dedupKey := strings.Join([]string{
		ownerName, strconv.FormatInt(ownerGen, 10), id.NoisePub(), node.NodeID(), node.NoisePub(), service, reqPath,
	}, "\x00")
	fileName := sanitizeProxyFileName(parsed.Path)

	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed {
		return "", errors.New("penbridge: media proxy closed")
	}
	// Read under p.mu: a sweep that runs after this finds the route.
	if owner != nil && !owner.current(ownerGen) {
		return "", errOwnerRetired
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
		owner:     owner,
		ownerGen:  ownerGen,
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
		p.removeRouteLocked(r)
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
		mediaProxies.mu.Lock()
		delete(mediaProxies.live, p)
		mediaProxies.mu.Unlock()
	})
	return p.closeErr
}

// sweepMediaOwner removes owner's routes of generations below below from every live proxy and cancels their requests.
func sweepMediaOwner(owner *penOwner, below int64) int {
	mediaProxies.mu.Lock()
	proxies := make([]*MediaProxy, 0, len(mediaProxies.live))
	for p := range mediaProxies.live {
		proxies = append(proxies, p)
	}
	mediaProxies.mu.Unlock()
	n := 0
	for _, p := range proxies {
		n += p.sweepOwner(owner, below)
	}
	return n
}

func (p *MediaProxy) sweepOwner(owner *penOwner, below int64) int {
	p.mu.Lock()
	defer p.mu.Unlock()
	n := 0
	for _, r := range p.byID {
		if r.owner == owner && r.ownerGen < below {
			p.removeRouteLocked(r)
			n++
		}
	}
	for s := range p.streams {
		if s.owner == owner && s.ownerGen < below && !s.stopped {
			s.stopped = true
			s.cancel()
			n++
		}
	}
	return n
}

func (p *MediaProxy) removeRouteLocked(r *proxyRoute) {
	p.lru.Remove(r.elem)
	delete(p.byID, r.routeID)
	delete(p.byDedupKey, r.dedupKey)
}

// lookupAndEnroll finds the route of urlPath and enrolls the request (cancel) in one critical section, before the
// request waits for a stream slot: a route whose owner was retired answers 410 and leaves, and a retirement committed
// after this finds the enrolled request. It returns the HTTP status to answer instead (0: serve).
func (p *MediaProxy) lookupAndEnroll(urlPath string, cancel context.CancelFunc) (proxyRouteTarget, *proxyStream, int) {
	parts := strings.Split(strings.TrimPrefix(urlPath, "/"), "/")
	if len(parts) != 4 || parts[0] != "m" {
		return proxyRouteTarget{}, nil, http.StatusNotFound
	}
	if subtle.ConstantTimeCompare([]byte(parts[1]), []byte(p.token)) != 1 {
		return proxyRouteTarget{}, nil, http.StatusNotFound
	}
	routeID := parts[2]
	p.mu.Lock()
	defer p.mu.Unlock()
	r, ok := p.byID[routeID]
	if !ok || p.closed {
		return proxyRouteTarget{}, nil, http.StatusNotFound
	}
	if r.retired() {
		p.removeRouteLocked(r)
		return proxyRouteTarget{}, nil, http.StatusGone
	}
	p.lru.MoveToFront(r.elem)
	s := &proxyStream{owner: r.owner, ownerGen: r.ownerGen, cancel: cancel}
	p.streams[s] = struct{}{}
	return proxyRouteTarget{
		id:        r.id,
		node:      r.node,
		service:   r.service,
		parsedURL: *r.parsedURL,
		owner:     r.owner,
		ownerGen:  r.ownerGen,
	}, s, 0
}

func (p *MediaProxy) unenroll(s *proxyStream) {
	p.mu.Lock()
	delete(p.streams, s)
	p.mu.Unlock()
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

// proxyWriteCancelHook runs at the start of a request's cancellation callback (tests only).
var proxyWriteCancelHook func()

func (p *MediaProxy) serveHTTP(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		w.Header().Set("Allow", "GET, HEAD")
		http.Error(w, "Method Not Allowed", http.StatusMethodNotAllowed)
		return
	}
	reqCtx, cancel := context.WithTimeout(r.Context(), maxProxyStreamDuration)
	defer cancel()
	route, enrolled, status := p.lookupAndEnroll(r.URL.Path, cancel)
	switch status {
	case 0:
	case http.StatusGone:
		http.Error(w, "Gone", http.StatusGone)
		return
	default:
		http.NotFound(w, r)
		return
	}
	defer p.unenroll(enrolled)
	stopProxyCancel := context.AfterFunc(p.ctx, cancel)
	defer stopProxyCancel()
	// A cancelled request (its owner retired, the proxy closed) must not stay in a write to a player that stopped
	// reading: that would hold its stream slot. The deadline ends the write. endWriteCancel runs before this handler
	// writes its own answer and before it returns: it stops the callback or, when the callback already started, waits
	// for it and clears the deadline, so a kept-alive connection never carries it into the next request.
	responses := http.NewResponseController(w)
	writeCancelled := make(chan struct{})
	stopWriteCancel := context.AfterFunc(reqCtx, func() {
		defer close(writeCancelled)
		if hook := proxyWriteCancelHook; hook != nil {
			hook()
		}
		_ = responses.SetWriteDeadline(time.Now())
	})
	var endOnce sync.Once
	endWriteCancel := func() {
		endOnce.Do(func() {
			if !stopWriteCancel() {
				<-writeCancelled
				_ = responses.SetWriteDeadline(time.Time{})
			}
		})
	}
	defer endWriteCancel()

	select {
	case p.sem <- struct{}{}:
		defer func() { <-p.sem }()
	case <-reqCtx.Done():
		return
	}
	// The owner may have been retired while this request waited for its slot.
	if route.owner != nil && !route.owner.current(route.ownerGen) {
		http.Error(w, "Gone", http.StatusGone)
		return
	}
	if reqCtx.Err() != nil {
		return
	}

	fence := ownerDialFence{owner: route.owner, gen: route.ownerGen}
	stream, err := p.dial(withOwnerDialFence(reqCtx, fence), route.id, route.node, route.service, p.dialTimeout)
	if err != nil {
		if fence.Canceled() {
			endWriteCancel()
			http.Error(w, "Gone", http.StatusGone)
			return
		}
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

	// The last check before the first upstream byte: a dial that came up after the retirement never sends its request.
	if fence.Canceled() {
		endWriteCancel()
		http.Error(w, "Gone", http.StatusGone)
		return
	}
	if reqCtx.Err() != nil {
		return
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
