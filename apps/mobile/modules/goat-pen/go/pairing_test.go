package penbridge

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"testing"
)

type pairingMetadata struct{ hash []byte }

func (m pairingMetadata) Code() string          { return "751843" }
func (m pairingMetadata) SAS() string           { return "sas" }
func (m pairingMetadata) HandshakeHash() []byte { return m.hash }

func TestPairingCarriesHandshakeHash(t *testing.T) {
	a, b := net.Pipe()
	defer a.Close()
	defer b.Close()
	hash := make([]byte, 32)
	for i := range hash {
		hash[i] = byte(i)
	}
	metadata := pairingMetadata{hash: hash}
	p := pairingFromStream(a, "node", metadata)
	sas := sha256.Sum256(append([]byte("goat-pair/1 sas"), p.HandshakeHash()...))
	wantCode := fmt.Sprintf("%06d", binary.BigEndian.Uint64(sas[:8])%1000000)
	if !bytes.Equal(p.HandshakeHash(), hash) || p.Code() != wantCode || p.SAS() != "sas" {
		t.Fatalf("pairing metadata hash=%x code=%q sas=%q", p.HandshakeHash(), p.Code(), p.SAS())
	}
	hash[0] ^= 0xff
	got := p.HandshakeHash()
	if got[0] != 0 {
		t.Fatal("pairing retained the stream's hash buffer")
	}
	got[1] ^= 0xff
	if p.HandshakeHash()[1] != 1 {
		t.Fatal("pairing exposed its hash buffer")
	}
}

func TestPairingSequentialHTTP(t *testing.T) {
	a, b := net.Pipe()
	defer a.Close()
	defer b.Close()
	p := newPairing(a, "node-id")
	defer p.Close()
	result := make(chan error, 1)
	go func() {
		r := bufio.NewReader(b)
		for _, status := range []int{202, 200, 204, 409} {
			req, err := http.ReadRequest(r)
			if err != nil {
				result <- err
				return
			}
			body, err := io.ReadAll(req.Body)
			if err != nil {
				result <- err
				return
			}
			if req.Host != "node-id" || req.Header.Get("Content-Type") != "application/json" || string(body) != "{}" {
				result <- fmt.Errorf("bad request")
				return
			}
			payload := "ok"
			if status == 204 {
				payload = ""
			}
			_, err = fmt.Fprintf(b, "HTTP/1.1 %d %s\r\nContent-Length: %d\r\n\r\n%s", status, http.StatusText(status), len(payload), payload)
			if err != nil {
				result <- err
				return
			}
		}
		result <- nil
	}()
	for _, status := range []int{202, 200, 204, 409} {
		res, err := p.Request("POST", "/api/pen/pair", "{}", 10000)
		if err != nil || res.Status() != status {
			t.Fatalf("got %v %v", res, err)
		}
	}
	if err := <-result; err != nil {
		t.Fatal(err)
	}
}

// A deadline closes the pairing stream: the caller gets an error, never a status, and the pairing is unusable after.
func TestPairingTimeoutIsErrorNeverStatus(t *testing.T) {
	a, b := net.Pipe()
	defer b.Close()
	p := newPairing(a, "node-id")
	defer p.Close()
	read := make(chan struct{})
	go func() {
		// Read the request, then never answer.
		_, _ = http.ReadRequest(bufio.NewReader(b))
		close(read)
	}()
	res, err := p.Request("GET", "/api/pen/pair/result", "", 100)
	if err == nil || res != nil {
		t.Fatalf("timeout gave %v %v, want an error and no response", res, err)
	}
	<-read
	if res, err := p.Request("GET", "/api/pen/pair/result", "", 1000); err == nil || res != nil {
		t.Fatalf("request after a timeout gave %v %v, want an error", res, err)
	}
}

// A POST with no body carries Content-Length 0 and no chunked encoding; a POST with a body carries its length.
func TestPairingEmptyPostHasNoBody(t *testing.T) {
	a, b := net.Pipe()
	defer b.Close()
	p := newPairing(a, "node-id")
	defer p.Close()
	got := make(chan *http.Request, 2)
	go func() {
		r := bufio.NewReader(b)
		for i := 0; i < 2; i++ {
			req, err := http.ReadRequest(r)
			if err != nil {
				close(got)
				return
			}
			_, _ = io.ReadAll(req.Body)
			got <- req
			_, _ = fmt.Fprint(b, "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n")
		}
	}()
	for _, body := range []string{"", "{}"} {
		if _, err := p.Request("POST", "/api/pen/pair", body, 1000); err != nil {
			t.Fatal(err)
		}
		req := <-got
		if req == nil {
			t.Fatal("server did not read the request")
		}
		if len(req.TransferEncoding) != 0 || req.ContentLength != int64(len(body)) {
			t.Fatalf("body %q went out as TE=%v CL=%d", body, req.TransferEncoding, req.ContentLength)
		}
	}
}

func TestPairingHeldResponse(t *testing.T) {
	a, b := net.Pipe()
	defer a.Close()
	defer b.Close()
	p := newPairing(a, "node")
	received := make(chan struct{})
	release := make(chan struct{})
	go func() {
		r, _ := http.ReadRequest(bufio.NewReader(b))
		io.Copy(io.Discard, r.Body)
		close(received)
		<-release
		fmt.Fprint(b, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
	}()
	result := make(chan error, 1)
	go func() { _, err := p.Request("GET", "/api/pen/pair/result", "", 10000); result <- err }()
	<-received
	select {
	case err := <-result:
		t.Fatalf("returned before response: %v", err)
	default:
	}
	close(release)
	if err := <-result; err != nil {
		t.Fatal(err)
	}
}
func TestPairingBrokenBody(t *testing.T) {
	a, b := net.Pipe()
	defer a.Close()
	p := newPairing(a, "node")
	go func() {
		r, _ := http.ReadRequest(bufio.NewReader(b))
		io.Copy(io.Discard, r.Body)
		fmt.Fprint(b, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nx")
		b.Close()
	}()
	_, err := p.Request("GET", "/result", "", 10000)
	if err == nil || !strings.Contains(err.Error(), "pairing body") {
		t.Fatalf("unexpected %v", err)
	}
}
