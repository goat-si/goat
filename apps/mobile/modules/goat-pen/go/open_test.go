package penbridge

import (
	"errors"
	"io"
	"net"
	"strings"
	"testing"
)

func TestCancelBeforeDialReturnsClosesLateStream(t *testing.T) {
	op := NewOp()
	started, release, closed := make(chan struct{}), make(chan struct{}), make(chan struct{})
	client, peer := net.Pipe()
	defer peer.Close()
	result := make(chan error, 1)
	go func() {
		_, err := op.run(10000, func() openResult {
			close(started)
			<-release
			if !op.attach(client) {
				close(closed)
				return openResult{err: errors.New("cancelled")}
			}
			return openResult{value: client, close: func() { client.Close() }}
		})
		result <- err
	}()
	<-started
	op.Cancel()
	if err := <-result; err == nil || !strings.HasPrefix(err.Error(), "cancelled") {
		t.Fatalf("got %v", err)
	}
	close(release)
	<-closed
	if _, err := peer.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
		t.Fatalf("late stream not closed: %v", err)
	}
}
func TestCancelAfterSuccessDoesNotCloseStream(t *testing.T) {
	op := NewOp()
	client, peer := net.Pipe()
	defer client.Close()
	defer peer.Close()
	result, err := op.run(10000, func() openResult {
		op.attach(client)
		return openResult{value: client, close: func() { client.Close() }}
	})
	if err != nil || result != client {
		t.Fatalf("open: %v", err)
	}
	op.Cancel()
	done := make(chan error, 1)
	go func() { _, err := client.Write([]byte("x")); done <- err }()
	b := make([]byte, 1)
	if _, err := peer.Read(b); err != nil || b[0] != 'x' {
		t.Fatalf("read: %v", err)
	}
	if err := <-done; err != nil {
		t.Fatal(err)
	}
}
func TestOpenTimeout(t *testing.T) {
	op := NewOp()
	release := make(chan struct{})
	defer close(release)
	_, err := op.run(1, func() openResult { <-release; return openResult{} })
	if err == nil || !strings.Contains(err.Error(), "timeout") {
		t.Fatalf("got %v", err)
	}
}

func TestCancelClosesAttachedHandshakeStream(t *testing.T) {
	op := NewOp()
	client, peer := net.Pipe()
	defer peer.Close()
	attached := make(chan struct{})
	result := make(chan error, 1)
	go func() {
		_, err := op.run(10000, func() openResult {
			if !op.attach(client) {
				return openResult{err: errors.New("cancelled")}
			}
			close(attached)
			_, err := client.Read(make([]byte, 1))
			return openResult{err: err}
		})
		result <- err
	}()
	<-attached
	op.Cancel()
	if err := <-result; err == nil || !strings.HasPrefix(err.Error(), "cancelled") {
		t.Fatalf("got %v", err)
	}
	if _, err := peer.Read(make([]byte, 1)); !errors.Is(err, io.EOF) {
		t.Fatalf("handshake stream not closed: %v", err)
	}
}
