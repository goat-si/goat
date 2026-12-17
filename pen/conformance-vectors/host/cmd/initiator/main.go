// Command initiator is the Go side of lane P1-A's T4 test (docs/design/devlog/2026-12-18-pen-host-rust-p1-a-proto.md): it
// runs Go's own Pen initiator (session.InitiateHandshake and Confirm, pen/internal/session) against a responder on the
// other end of its standard input and output, so crates/goat2-pen-proto/tests/proto_go_initiator.rs can drive the Rust
// responder with a real Go peer.
//
// Framing on stdin and stdout: a data frame is a 4-byte big-endian length and the bytes; a close is the length
// 0xFFFFFFFF followed by a 2-byte big-endian close code. The case comes as one JSON argument (-case). stderr carries one
// "initiator-ready <noisePub>" line before message 1 and one "initiator-result <json>" line at the end.
//
// Test-only (decision D4): nothing imports it and no production code changes.
package main

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/session"
)

// spec is one handshake case.
type spec struct {
	NodeID   string          `json:"nodeId"`
	NoisePub string          `json:"noisePub"`
	Kind     int             `json:"kind"`
	PSK      string          `json:"psk"`
	PQ       string          `json:"pq"`
	Payload  session.Payload `json:"payload"`
	// RawPayload, when set, is sent instead of Payload as message 1's JSON (a non-canonical initiator).
	RawPayload json.RawMessage `json:"rawPayload"`
	Records    int             `json:"records"`
}

// result is what the initiator saw.
type result struct {
	OK            bool   `json:"ok"`
	Hybrid        bool   `json:"hybrid,omitempty"`
	HandshakeHash string `json:"handshakeHash,omitempty"`
	Records       int    `json:"records,omitempty"`
	Code          int    `json:"code,omitempty"`
	Refused       string `json:"refused,omitempty"`
	PQRequired    bool   `json:"pqRequired,omitempty"`
	BadMessage2   bool   `json:"badMessage2,omitempty"`
	Error         string `json:"error,omitempty"`
}

const closeMark = 0xFFFFFFFF

// pipeConn is a relay.Conn over the framed stdio. Frames and the close arrive on one channel in the order they were
// read, so a close never overtakes the frame before it (an explained refusal is message 2 and then the close).
type pipeConn struct {
	w      *bufio.Writer
	wmu    sync.Mutex
	events chan event
	// closed is the close code once Recv has returned it; every later Recv returns it again.
	closed uint16
}

// event is one frame, or the close (code set) that ends the stream.
type event struct {
	data []byte
	code uint16
}

func newPipeConn(r io.Reader, w io.Writer) *pipeConn {
	c := &pipeConn{w: bufio.NewWriter(w), events: make(chan event, 16)}
	go func() {
		br := bufio.NewReader(r)
		var head [4]byte
		for {
			if _, err := io.ReadFull(br, head[:]); err != nil {
				c.events <- event{code: 1006}
				return
			}
			n := binary.BigEndian.Uint32(head[:])
			if n == closeMark {
				var code [2]byte
				if _, err := io.ReadFull(br, code[:]); err != nil {
					c.events <- event{code: 1006}
					return
				}
				c.events <- event{code: binary.BigEndian.Uint16(code[:])}
				return
			}
			b := make([]byte, n)
			if _, err := io.ReadFull(br, b); err != nil {
				c.events <- event{code: 1006}
				return
			}
			c.events <- event{data: b}
		}
	}()
	return c
}

func (c *pipeConn) write(head []byte, body []byte) error {
	c.wmu.Lock()
	defer c.wmu.Unlock()
	if _, err := c.w.Write(head); err != nil {
		return err
	}
	if _, err := c.w.Write(body); err != nil {
		return err
	}
	return c.w.Flush()
}

func (c *pipeConn) Send(p []byte) error {
	var head [4]byte
	binary.BigEndian.PutUint32(head[:], uint32(len(p)))
	return c.write(head[:], p)
}

func (c *pipeConn) Recv(ctx context.Context) ([]byte, error) {
	if c.closed != 0 {
		return nil, &relay.CloseError{Code: c.closed}
	}
	select {
	case e := <-c.events:
		if e.code != 0 {
			c.closed = e.code
			return nil, &relay.CloseError{Code: e.code}
		}
		return e.data, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func (c *pipeConn) Close(code uint16) error {
	var head [4]byte
	binary.BigEndian.PutUint32(head[:], closeMark)
	var b [2]byte
	binary.BigEndian.PutUint16(b[:], code)
	return c.write(head[:], b[:])
}

func main() {
	caseJSON := flag.String("case", "", "the handshake case as JSON")
	flag.Parse()
	if err := run(*caseJSON); err != nil {
		fmt.Fprintln(os.Stderr, "initiator:", err)
		os.Exit(1)
	}
}

func run(caseJSON string) error {
	var s spec
	if err := json.Unmarshal([]byte(caseJSON), &s); err != nil {
		return fmt.Errorf("case: %w", err)
	}
	mode, err := session.ParsePQMode(s.PQ)
	if err != nil {
		return err
	}
	session.SetPQMode(mode)
	noisePub, err := ident.DecodeKey(s.NoisePub)
	if err != nil {
		return err
	}
	var psk []byte
	if s.PSK != "" {
		if psk, err = hex.DecodeString(s.PSK); err != nil {
			return err
		}
	}
	id, err := ident.Generate(nil)
	if err != nil {
		return err
	}
	var payload any = s.Payload
	if len(s.RawPayload) > 0 {
		payload = s.RawPayload
	}
	fmt.Fprintf(os.Stderr, "initiator-ready %s\n", base64.RawURLEncoding.EncodeToString(id.NoisePub))
	conn := newPipeConn(os.Stdin, os.Stdout)
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	res := handshake(ctx, conn, s, noisePub, id, psk, payload)
	out, err := json.Marshal(res)
	if err != nil {
		return err
	}
	fmt.Fprintf(os.Stderr, "initiator-result %s\n", out)
	return nil
}

func handshake(ctx context.Context, conn *pipeConn, s spec, noisePub []byte, id *ident.Identity, psk []byte, payload any) result {
	fail := func(err error) result {
		r := result{Code: int(relay.CodeOf(err)), Error: err.Error()}
		var refused *session.RefusedError
		if errors.As(err, &refused) {
			r.Refused = refused.Reason
		}
		r.PQRequired = errors.Is(err, session.ErrPQRequired)
		r.BadMessage2 = errors.Is(err, session.ErrBadMessage2)
		return r
	}
	p, err := session.InitiateHandshake(ctx, conn, byte(s.Kind), s.NodeID, noisePub, id, psk, payload)
	if err != nil {
		return fail(err)
	}
	sec, err := p.Confirm()
	if err != nil {
		return fail(err)
	}
	for i := 0; i < s.Records; i++ {
		if err := sec.Send([]byte(fmt.Sprintf("ping %d", i))); err != nil {
			return fail(err)
		}
		got, err := sec.Recv(ctx)
		if err != nil {
			return fail(err)
		}
		if want := fmt.Sprintf("pong %d", i); string(got) != want {
			return fail(fmt.Errorf("record %d: got %q, want %q", i, got, want))
		}
	}
	sec.Close(1000)
	return result{OK: true, Hybrid: sec.Hybrid, HandshakeHash: hex.EncodeToString(sec.HandshakeHash), Records: s.Records}
}
