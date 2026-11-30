package penbridge

import (
	"bufio"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"testing"
)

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
