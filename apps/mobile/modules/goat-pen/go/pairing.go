package penbridge

import (
	"bufio"
	"bytes"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// Pairing is one ordered HTTP/1.1 exchange over a pairing stream.
type Pairing struct {
	stream          io.ReadWriteCloser
	reader          *bufio.Reader
	host, code, sas string
	handshakeHash   []byte
	mu              sync.Mutex
	closeOnce       sync.Once
}

// PairResponse is the gomobile-compatible HTTP response.
type PairResponse struct {
	status int
	body   string
}

func (r *PairResponse) Status() int  { return r.status }
func (r *PairResponse) Body() string { return r.body }

// OpenPairing opens a pairing stream. Closing it does not confirm pairing.
func (o *Op) OpenPairing(id *mobile.Identity, node *mobile.Node, service string, invite []byte, timeoutMs int) (*Pairing, error) {
	if id == nil || node == nil {
		return nil, errors.New("penbridge: identity and node are required")
	}
	v, err := o.run(timeoutMs, func() openResult {
		tunnelPool.closeIdleForNode(id, node)
		s, err := mobile.Pair(id, node, service, invite, timeoutMs)
		if err != nil {
			return openResult{err: classifyOpen(err)}
		}
		conn := &streamIO{stream: s}
		if !o.attach(conn) {
			return openResult{err: errors.New("cancelled")}
		}
		p := pairingFromStream(conn, node.NodeID(), s)
		return openResult{value: p, close: func() { p.Close() }}
	})
	if err != nil {
		return nil, err
	}
	return v.(*Pairing), nil
}

func newPairing(stream io.ReadWriteCloser, host string) *Pairing {
	return &Pairing{stream: stream, reader: bufio.NewReader(stream), host: host}
}
func pairingFromStream(stream io.ReadWriteCloser, host string, metadata interface {
	Code() string
	SAS() string
	HandshakeHash() []byte
}) *Pairing {
	p := newPairing(stream, host)
	p.code, p.sas = metadata.Code(), metadata.SAS()
	p.handshakeHash = bytes.Clone(metadata.HandshakeHash())
	return p
}
func (p *Pairing) Code() string          { return p.code }
func (p *Pairing) SAS() string           { return p.sas }
func (p *Pairing) HandshakeHash() []byte { return bytes.Clone(p.handshakeHash) }

// Request sends one complete HTTP request. A deadline failure closes this stream.
func (p *Pairing) Request(method, path, jsonBody string, timeoutMs int) (*PairResponse, error) {
	if method != "GET" && method != "POST" {
		return nil, errors.New("penbridge: unsupported pairing method")
	}
	if timeoutMs <= 0 {
		return nil, errors.New("penbridge: invalid timeout")
	}
	if !strings.HasPrefix(path, "/") || strings.HasPrefix(path, "//") {
		return nil, errors.New("penbridge: invalid path")
	}
	u, err := url.ParseRequestURI(path)
	if err != nil {
		return nil, err
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	// An empty body is sent as none (http.NoBody), never as a chunked empty body.
	var body io.ReadCloser = http.NoBody
	if jsonBody != "" {
		body = io.NopCloser(strings.NewReader(jsonBody))
	}
	req := &http.Request{Method: method, URL: u, Host: p.host, Header: make(http.Header), Body: body, ContentLength: int64(len(jsonBody))}
	req.Header.Set("Content-Type", "application/json")
	fired := make(chan struct{})
	timer := time.AfterFunc(time.Duration(timeoutMs)*time.Millisecond, func() { p.Close(); close(fired) })
	defer func() {
		if !timer.Stop() {
			<-fired
		}
	}()
	if err := req.Write(p.stream); err != nil {
		return nil, fmt.Errorf("pairing request: %w", err)
	}
	resp, err := http.ReadResponse(p.reader, req)
	if err != nil {
		return nil, fmt.Errorf("pairing response: %w", err)
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxMessageBytes+1))
	if err != nil {
		return nil, fmt.Errorf("pairing body: %w", err)
	}
	if len(data) > maxMessageBytes {
		p.Close()
		return nil, errors.New("pairing response exceeds limit")
	}
	return &PairResponse{status: resp.StatusCode, body: string(bytes.Clone(data))}, nil
}
func (p *Pairing) Close() error {
	var err error
	p.closeOnce.Do(func() { err = p.stream.Close() })
	return err
}
