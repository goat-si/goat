package relayserver

import (
	"bytes"
	"testing"
	"time"
)

// testBudget is the budget of a socket from address ip.
func testBudget(s *Server, ip string) *budget {
	s.mu.Lock()
	defer s.mu.Unlock()
	return &budget{srv: s, src: s.shareLocked(ip)}
}

// testSock is a socket from address ip writing to ws, joined to rm.
func testSock(s *Server, rm *room, role int, sid uint32, ip string, ws wsWriter) *sock {
	k := &sock{srv: s, room: rm, role: role, sid: sid, ip: ip, authed: role == roleNode, budget: testBudget(s, ip)}
	k.out = newOutq(ws, time.Hour, k.budget)
	if role == roleNode {
		rm.uplink = k
	} else {
		rm.clients[sid] = k
	}
	return k
}

// A full relay ends the sessions of whoever holds the memory, not whoever sends next: clients from
// one source that stop reading fill at most that source's share, and a session in another room,
// from another source, keeps working.
func TestClientsThatStopReadingFillOnlyTheirSourcesShareOfTheQueueBudget(t *testing.T) {
	s := New(DefaultLimits())
	s.MaxQueued = 64 << 20
	const greedy = "198.51.100.7"
	chunk := make([]byte, 64<<10)
	for range 2 {
		rm := &room{srv: s, clients: map[uint32]*sock{}}
		testSock(s, rm, roleNode, 0, greedy, stalled(t))
		for sid := uint32(1); sid <= 31; sid++ {
			c := testSock(s, rm, roleClient, sid, greedy, stalled(t))
			rm.mu.Lock()
			for range (SocketWindow - RelayHeadroom) / len(chunk) {
				if c.closed {
					break
				}
				rm.toClient(c, chunk)
			}
			rm.mu.Unlock()
		}
	}
	other := &room{srv: s, clients: map[uint32]*sock{}}
	testSock(s, other, roleNode, 0, "203.0.113.1", stalled(t))
	honest := testSock(s, other, roleClient, 1, "203.0.113.2", stalled(t))
	other.mu.Lock()
	other.onClientData(honest, make([]byte, 1<<10))
	other.mu.Unlock()
	if honest.closed {
		t.Fatalf("a session from another source ended once one source filled the relay (%d bytes queued)", s.Queued())
	}
}

func isDone(q *outq) bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	return q.done
}

// fill queues size bytes to c in 64 KiB messages.
func fill(rm *room, c *sock, size int) {
	rm.mu.Lock()
	defer rm.mu.Unlock()
	for sent := 0; sent < size && !c.closed; sent += 64 << 10 {
		rm.toClient(c, make([]byte, 64<<10))
	}
}

// Every message up to 96 KiB is read without a charge to the shared large-read pool, also when
// that pool is full.
func TestAMessageOfUpTo96KiBIsReadWithAFullLargeReadPool(t *testing.T) {
	s := New(DefaultLimits())
	s.reading.Store(s.maxReading())
	for _, size := range []int{73 << 10, 96 << 10} {
		data, err := readMessage(bytes.NewReader(make([]byte, size)), MessageMax, testBudget(s, "192.0.2.1"))
		if err != nil || len(data) != size {
			t.Fatalf("a %d-byte message with the pool full: %d bytes, %v", size, len(data), err)
		}
	}
}

// stalled is a socket of its own that stopped reading, released when the test ends.
func stalled(t *testing.T) *stalledWS {
	ws := &stalledWS{release: make(chan struct{})}
	t.Cleanup(func() { close(ws.release) })
	return ws
}

// timerNever is an idle timer that does not fire during a test.
func timerNever() *time.Timer { return time.NewTimer(time.Hour) }

// heavyFairShare never underflows or drops below LightSession even when a room holds more than
// SocketWindow/LightSession (256) simultaneous client sessions.
func TestHeavyFairShareClampsAtLightSessionWithoutUnderflow(t *testing.T) {
	cases := []struct {
		others int
		want   int
	}{
		{0, SocketWindow - LightSession},
		{1, SocketWindow - LightSession},
		{254, 2 * LightSession},
		{255, LightSession},
		{256, LightSession},
		{300, LightSession},
	}
	for _, tc := range cases {
		got := heavyFairShare(tc.others)
		if got != tc.want {
			t.Errorf("heavyFairShare(%d) = %d, want %d", tc.others, got, tc.want)
		}
		if got < LightSession || uint64(got) > uint64(SocketWindow) {
			t.Errorf("heavyFairShare(%d) = %d out of [%d, %d]", tc.others, got, LightSession, SocketWindow)
		}
	}

	// End-to-end check on onClientData with 260 clients (others = 259 > SocketWindow/LightSession):
	// a heavy session exceeding LightSession must be closed instead of bypassing the window via uint64 underflow.
	s := New(DefaultLimits())
	rm := &room{srv: s, clients: map[uint32]*sock{}}
	up := testSock(s, rm, roleNode, 0, "192.0.2.1", stalled(t))
	var heavy, light *sock
	for sid := uint32(1); sid <= 260; sid++ {
		c := testSock(s, rm, roleClient, sid, "192.0.2.2", stalled(t))
		if sid == 1 {
			heavy = c
		} else if sid == 2 {
			light = c
		}
	}
	rm.mu.Lock()
	rm.onClientData(heavy, make([]byte, LightSession+1))
	rm.onClientData(light, make([]byte, 1024))
	rm.mu.Unlock()
	if !heavy.closed {
		t.Fatal("heavy session with 259 other sessions stayed open past clamped LightSession share")
	}
	if light.closed || up.closed {
		t.Fatalf("light session (%v) or uplink (%v) closed unexpectedly", light.closed, up.closed)
	}
}
