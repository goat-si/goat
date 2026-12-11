package penbridge

import (
	"context"
	"encoding/binary"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/coder/websocket"
)

// readClose reads from the host side until the socket's close arrives and returns its status.
func readClose(t *testing.T, p *websocket.Conn) websocket.StatusCode {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	for {
		if _, _, err := p.Read(ctx); err != nil {
			return websocket.CloseStatus(err)
		}
	}
}

func hostWrite(p *websocket.Conn, b []byte) {
	go func() { _ = p.Write(context.Background(), websocket.MessageBinary, b) }()
}

func TestSchemaBinaryWithoutGrantClosesWith1003(t *testing.T) {
	s, p, _ := pair(t)
	hostWrite(p, encodeSchemaBinary(sbStreamControl, 0, 0, []byte("{}")))
	codes := make(chan websocket.StatusCode, 1)
	go func() { codes <- readClose(t, p) }()
	if _, err := s.RecvText(); err == nil || !strings.Contains(err.Error(), "binary") {
		t.Fatalf("unexpected: %v", err)
	}
	if code := <-codes; code != websocket.StatusUnsupportedData {
		t.Fatalf("close %d, want 1003", code)
	}
	if err := s.SendSchemaBinary("{}"); err == nil {
		t.Fatal("sent schema-binary without a grant")
	}
}

func TestSchemaBinaryGrantChecks(t *testing.T) {
	s, _, _ := pair(t)
	for _, bad := range []string{
		"codec/schema-binary-v1",
		"flow/credit-window-v1",
		"codec/schema-binary-v1,flow/credit-window-v1,codec/zstd-v1",
		"transport/quic-v1,codec/schema-binary-v1,flow/credit-window-v1",
	} {
		if err := s.EnableSchemaBinary(bad); err == nil {
			t.Fatalf("grant %q accepted", bad)
		}
	}
	if err := s.EnableSchemaBinary(""); err != nil || s.schemaBinaryEnabled() {
		t.Fatalf("empty grant: %v enabled=%v", err, s.schemaBinaryEnabled())
	}
	if err := s.EnableSchemaBinary(SchemaBinaryOffer()); err != nil || !s.schemaBinaryEnabled() {
		t.Fatalf("full grant: %v", err)
	}
	if err := s.EnableSchemaBinary(SchemaBinaryOffer()); err == nil {
		t.Fatal("enabled twice")
	}
}

func TestSchemaBinaryRoundTripAndS2Acks(t *testing.T) {
	s, p, _ := pair(t)
	if err := s.EnableSchemaBinary(" codec/schema-binary-v1 , flow/credit-window-v1 "); err != nil {
		t.Fatal(err)
	}
	hostWrite(p, encodeSchemaBinary(sbStreamControl, 0, 0, []byte(`{"type":"hello"}`)))
	if text, err := s.RecvText(); err != nil || text != `{"type":"hello"}` {
		t.Fatalf("recv %q %v", text, err)
	}

	sent := make(chan error, 1)
	go func() { sent <- s.SendSchemaBinary(`{"type":"ping"}`) }()
	typ, b, err := p.Read(context.Background())
	if err != nil || typ != websocket.MessageBinary {
		t.Fatalf("read %v %v", typ, err)
	}
	frame, err := decodeSchemaBinary(b)
	if err != nil || frame.stream != sbStreamControl || string(frame.payload) != `{"type":"ping"}` {
		t.Fatalf("decoded %+v %v", frame, err)
	}
	if err := <-sent; err != nil {
		t.Fatal(err)
	}

	// Eight S2 frames: acknowledged after the 4th and the 8th (ackWindow=4).
	acks := make(chan uint32, 8)
	go func() {
		for {
			typ, b, err := p.Read(context.Background())
			if err != nil {
				close(acks)
				return
			}
			if f, err := decodeSchemaBinary(b); typ == websocket.MessageBinary && err == nil && f.flags == sbFlagAck {
				acks <- f.seq
			}
		}
	}()
	for seq := uint32(0); seq < 8; seq++ {
		hostWrite(p, encodeSchemaBinary(sbStreamVT, 0, seq, []byte(`{"type":"terminal_output"}`)))
		if text, err := s.RecvText(); err != nil || !strings.Contains(text, "terminal_output") {
			t.Fatalf("S2 %d: %q %v", seq, text, err)
		}
	}
	for _, want := range []uint32{3, 7} {
		select {
		case got := <-acks:
			if got != want {
				t.Fatalf("ack through %d, want %d", got, want)
			}
		case <-time.After(5 * time.Second):
			t.Fatalf("no ack through %d", want)
		}
	}
}

func TestSchemaBinaryRefusesOversizeCompressedAndOutOfOrderFrames(t *testing.T) {
	oversize := encodeSchemaBinary(sbStreamBulkForTest, 0, 0, nil)
	binary.BigEndian.PutUint32(oversize[12:16], 9*1024*1024)
	compressed := encodeSchemaBinary(sbStreamControl, sbFlagZstd, 0, []byte("xx"))
	cases := []struct {
		name  string
		frame []byte
		want  websocket.StatusCode
	}{
		{"over the cap before decoding", oversize, websocket.StatusMessageTooBig},
		{"zstd never offered", compressed, websocket.StatusUnsupportedData},
		{"S2 gap", encodeSchemaBinary(sbStreamVT, 0, 5, []byte("{}")), websocket.StatusProtocolError},
		{"not UTF-8", encodeSchemaBinary(sbStreamControl, 0, 0, []byte{0xff}), websocket.StatusInvalidFramePayloadData},
		{"acknowledgement from the host", encodeSchemaBinary(sbStreamVT, sbFlagAck, 0, nil), websocket.StatusProtocolError},
		{"truncated", []byte("GSB1"), websocket.StatusProtocolError},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			s, p, _ := pair(t)
			if err := s.EnableSchemaBinary(SchemaBinaryOffer()); err != nil {
				t.Fatal(err)
			}
			hostWrite(p, c.frame)
			codes := make(chan websocket.StatusCode, 1)
			go func() { codes <- readClose(t, p) }()
			_, err := s.RecvText()
			if err == nil || !strings.HasPrefix(err.Error(), "broken: schema-binary") {
				t.Fatalf("unexpected: %v", err)
			}
			if code := <-codes; code != c.want {
				t.Fatalf("close %d, want %d", code, c.want)
			}
		})
	}
}

const sbStreamBulkForTest = 1

// A whole frame is one 8 MiB message: the largest payload is 8 MiB less the header, on both sides.
func TestSchemaBinaryFrameFitsOneMessage(t *testing.T) {
	s, p, _ := pair(t)
	p.SetReadLimit(maxMessageBytes)
	if err := s.EnableSchemaBinary(SchemaBinaryOffer()); err != nil {
		t.Fatal(err)
	}
	if err := s.SendSchemaBinary(strings.Repeat("x", schemaBinaryMaxWire+1)); err == nil {
		t.Fatal("a frame over one message was accepted")
	}
	sent := make(chan error, 1)
	go func() { sent <- s.SendSchemaBinary(strings.Repeat("x", schemaBinaryMaxWire)) }()
	_, b, err := p.Read(context.Background())
	if err != nil || len(b) != maxMessageBytes {
		t.Fatalf("read %d %v", len(b), err)
	}
	if err := <-sent; err != nil {
		t.Fatal(err)
	}
	if f, err := decodeSchemaBinary(b); err != nil || len(f.payload) != schemaBinaryMaxWire {
		t.Fatalf("decode %d %v", len(f.payload), err)
	}
	over := encodeSchemaBinary(sbStreamControl, 0, 0, nil)
	binary.BigEndian.PutUint32(over[16:20], schemaBinaryMaxWire+1)
	if _, err := decodeSchemaBinary(over); err == nil || !strings.Contains(err.Error(), "8 MiB") {
		t.Fatalf("over-cap wire length: %v", err)
	}
}

// The grant is applied inside RecvText, before it returns: an S2 frame right behind the grant is
// accepted, never refused with 1003.
func TestOfferAppliesTheGrantBeforeTheNextFrame(t *testing.T) {
	s, p, _ := pair(t)
	offered := make(chan error, 1)
	go func() { offered <- s.OfferSchemaBinary("n1") }()
	_, b, err := p.Read(context.Background())
	if err != nil || !strings.Contains(string(b), `"offer":["codec/schema-binary-v1","flow/credit-window-v1"]`) || !strings.Contains(string(b), `"reqId":"n1"`) {
		t.Fatalf("offer %s %v", b, err)
	}
	if err := <-offered; err != nil {
		t.Fatal(err)
	}
	go func() {
		_ = p.Write(context.Background(), websocket.MessageText, []byte(`{"type":"transport_negotiated","reqId":"n1","granted":["codec/schema-binary-v1","flow/credit-window-v1"]}`))
		_ = p.Write(context.Background(), websocket.MessageBinary, encodeSchemaBinary(sbStreamVT, 0, 0, []byte(`{"type":"terminal_output"}`)))
	}()
	if text, err := s.RecvText(); err != nil || !strings.Contains(text, "transport_negotiated") {
		t.Fatalf("grant %q %v", text, err)
	}
	if text, err := s.RecvText(); err != nil || text != `{"type":"terminal_output"}` {
		t.Fatalf("S2 right after the grant: %q %v", text, err)
	}
	if err := s.OfferSchemaBinary("n2"); err == nil {
		t.Fatal("offered twice")
	}
}

func TestARefusedGrantKeepsText(t *testing.T) {
	s, p, _ := pair(t)
	go func() { _ = s.OfferSchemaBinary("n1") }()
	_, _, _ = p.Read(context.Background())
	go func() {
		_ = p.Write(context.Background(), websocket.MessageText, []byte(`{"type":"transport_negotiated","reqId":"n1","granted":["codec/schema-binary-v1"]}`))
	}()
	if _, err := s.RecvText(); err != nil {
		t.Fatal(err)
	}
	if s.schemaBinaryEnabled() {
		t.Fatal("a half grant enabled binary")
	}
}

func TestSchemaBinaryErrorsCarryTheirCloseCode(t *testing.T) {
	_, err := decodeSchemaBinary([]byte("short"))
	var sbErr *schemaBinaryError
	if !errors.As(err, &sbErr) || sbErr.code != websocket.StatusProtocolError {
		t.Fatalf("unexpected: %v", err)
	}
}
