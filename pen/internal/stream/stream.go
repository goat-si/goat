// Package stream carries a TCP byte stream over a secure session: DATA, FIN and CREDIT records.
package stream

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"sync"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relay"
	"github.com/goat-si/goat/apps/pen/internal/wire"
)

// Inner record types.
const (
	TypeData   byte = 0x00
	TypeFin    byte = 0x01
	TypeCredit byte = 0x02
)

const (
	// MaxData is the largest DATA payload in one record.
	MaxData = 65518
	// Window is the uncredited DATA a sender may have in flight.
	Window = 512 << 10
	// CreditEvery is how much consumed DATA triggers a CREDIT.
	CreditEvery = 64 << 10
	// CreditIdleFlush is how long unreturned consumed credit waits while the receive side is idle
	// before flushing a CREDIT record so senders never stall below CreditEvery.
	CreditIdleFlush = 1 * time.Second

	outboundDataQueueCap = 4
)

// Timer is a cancellable single-shot timer for deterministic idle credit flushing.
type Timer interface {
	C() <-chan struct{}
	Stop() bool
}

type stdTimer struct {
	t    *time.Timer
	ch   chan struct{}
	stop chan struct{}
	once sync.Once
}

func newStdTimer(d time.Duration) Timer {
	st := &stdTimer{
		t:    time.NewTimer(d),
		ch:   make(chan struct{}),
		stop: make(chan struct{}),
	}
	go func() {
		select {
		case <-st.t.C:
			close(st.ch)
		case <-st.stop:
		}
	}()
	return st
}

func (s *stdTimer) C() <-chan struct{} { return s.ch }

func (s *stdTimer) Stop() bool {
	stopped := s.t.Stop()
	s.once.Do(func() { close(s.stop) })
	return stopped
}

// SpliceOptions configures optional stream splice timers (primarily for deterministic testing).
type SpliceOptions struct {
	// CreditIdleFlush overrides CreditIdleFlush when positive.
	CreditIdleFlush time.Duration
	// NewTimer overrides the single-shot timer constructor when non-nil.
	NewTimer func(d time.Duration) Timer
}

// Link is the secure record channel a stream runs on.
type Link interface {
	Send(p []byte) error
	Recv(ctx context.Context) ([]byte, error)
	Close(code uint16) error
}

var errProtocol = &relay.CloseError{Code: wire.CodeCrypto}

// deliveredError is a Splice error that came after the peer's whole stream had reached w.
type deliveredError struct{ err error }

func (e *deliveredError) Error() string { return e.err.Error() }
func (e *deliveredError) Unwrap() error { return e.err }

// Delivered reports whether err is from a Splice that had already written everything the peer sent, up to its FIN,
// to w, so only the other direction was cut. A write still in progress when the error arrived counts as not
// delivered: Splice cannot wait on a reader that may never read. The decision is conservative: a caller that resets
// may drop bytes w had accepted but its reader had not read, and never ends a short stream cleanly.
func Delivered(err error) bool {
	var d *deliveredError
	return errors.As(err, &d)
}

// Splice copies r into the session and the session into w. It ends cleanly (nil) when both sides
// sent FIN and the peer's data reached w; closeWrite (may be nil) half-closes w at the peer's FIN.
// On error it closes the link and returns at once; the caller closes r and w to release the copy.
func Splice(ctx context.Context, link Link, r io.Reader, w io.Writer, closeWrite func() error) error {
	return SpliceWithOptions(ctx, link, r, w, closeWrite, SpliceOptions{})
}

// SpliceWithOptions is Splice with injectable idle-credit timing options.
func SpliceWithOptions(ctx context.Context, link Link, r io.Reader, w io.Writer, closeWrite func() error, opts SpliceOptions) error {
	idleFlush := opts.CreditIdleFlush
	if idleFlush <= 0 {
		idleFlush = CreditIdleFlush
	}
	newTimer := opts.NewTimer
	if newTimer == nil {
		newTimer = newStdTimer
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	rctx, rcancel := context.WithCancel(ctx)
	defer rcancel()
	s := &splice{
		link:       link,
		stopReader: rcancel,
		idleFlush:  idleFlush,
		newTimer:   newTimer,
		dataCh:     make(chan []byte, outboundDataQueueCap),
		creditWake: make(chan struct{}, 1),
		writerWake: make(chan struct{}, 1),
		failedCh:   make(chan struct{}),
	}
	s.senderCond = sync.NewCond(&s.mu)
	errc := make(chan error, 4)
	go func() { errc <- s.sender(ctx, r) }()
	go func() { errc <- s.writer(w, closeWrite) }()
	go func() { errc <- s.reader(rctx) }()
	go func() { errc <- s.outboundPump() }()
	for range 4 {
		if err := <-errc; err != nil {
			s.fail(err)
			code := relay.CodeOf(err)
			if code == 0 {
				code = wire.CodeOffline
			}
			link.Close(code)
			if s.delivered() {
				return &deliveredError{err}
			}
			return err
		}
	}
	link.Close(wire.CodeNormal)
	return nil
}

type splice struct {
	link       Link
	stopReader context.CancelFunc
	idleFlush  time.Duration
	newTimer   func(time.Duration) Timer

	// Outbound channel separation: dataCh carries DATA and final FIN frames;
	// creditQueued + creditWake carry high-priority CREDIT updates completely decoupled from dataCh.
	dataCh     chan []byte
	creditWake chan struct{}
	writerWake chan struct{}
	failedCh   chan struct{}

	mu           sync.Mutex
	senderCond   *sync.Cond
	failed       error
	inflight     int // DATA payload sent and not yet credited to us
	pending      int // DATA payload received and not yet credited by us
	creditQueued int // consumed DATA queued on the dedicated priority credit path
	creditsDone  bool
	queue        [][]byte
	peerFin      bool
	sentFin      bool
	writing      bool // the writer holds DATA taken from queue that w has not yet returned from
}

func (s *splice) wakePump() {
	select {
	case s.creditWake <- struct{}{}:
	default:
	}
}

func (s *splice) wakeWriter() {
	select {
	case s.writerWake <- struct{}{}:
	default:
	}
}

// delivered reports whether the peer sent FIN and every DATA before it has been written to w. It reads the state
// itself, not the writer's progress, so a writer still busy after its last write (a CREDIT) does not hide it.
func (s *splice) delivered() bool {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.peerFin && len(s.queue) == 0 && !s.writing
}

func (s *splice) fail(err error) {
	s.mu.Lock()
	if s.failed == nil {
		s.failed = err
		close(s.failedCh)
	}
	s.mu.Unlock()
	s.senderCond.Broadcast()
	s.wakeWriter()
	s.wakePump()
}

func (s *splice) enqueueCredit(n int) {
	if n <= 0 {
		return
	}
	s.mu.Lock()
	s.creditQueued += n
	s.mu.Unlock()
	s.wakePump()
}

func (s *splice) finishCredits() {
	s.mu.Lock()
	s.creditsDone = true
	s.mu.Unlock()
	s.wakePump()
}

// takeQueuedCredit atomically claims any queued priority credit and decrements s.pending
// immediately before link.Send(TypeCredit).
func (s *splice) takeQueuedCredit() (credit int, creditsDone bool, failed bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.failed != nil {
		return 0, true, true
	}
	credit = s.creditQueued
	if credit > 0 {
		s.creditQueued = 0
		s.pending -= credit
	}
	return credit, s.creditsDone, false
}

func (s *splice) sendCreditFrame(n int) {
	rec := make([]byte, 5)
	rec[0] = TypeCredit
	binary.LittleEndian.PutUint32(rec[1:], uint32(n))
	// Best effort: a peer that finished may close before our CREDIT; a dead link surfaces
	// in the reader, which sees the peer's FIN or the close in order.
	_ = s.link.Send(rec)
}

// outboundPump is the sole caller of link.Send. It always drains queued CREDIT updates on the
// dedicated credit path strictly ahead of queued DATA/FIN frames in dataCh.
func (s *splice) outboundPump() error {
	dataCh := s.dataCh
	for {
		if c, creditsDone, failed := s.takeQueuedCredit(); failed {
			return nil
		} else if c > 0 {
			s.sendCreditFrame(c)
			continue
		} else if dataCh == nil && creditsDone {
			return nil
		}

		select {
		case <-s.failedCh:
			return nil
		case <-s.creditWake:
			continue
		case frame, ok := <-dataCh:
			if !ok {
				dataCh = nil
				continue
			}
			// Go select chooses pseudo-randomly when both creditWake and dataCh are ready:
			// drain any queued CREDIT strictly ahead of this DATA/FIN frame.
			if c, _, failed := s.takeQueuedCredit(); failed {
				return nil
			} else if c > 0 {
				s.sendCreditFrame(c)
			}
			if len(frame) == 1 && frame[0] == TypeFin {
				s.mu.Lock()
				s.sentFin = true
				s.mu.Unlock()
				if err := s.link.Send(frame); err != nil {
					return err
				}
				s.mu.Lock()
				both := s.peerFin
				s.mu.Unlock()
				if both {
					s.stopReader()
				}
				continue
			}
			if err := s.link.Send(frame); err != nil {
				return err
			}
		}
	}
}

func (s *splice) sender(ctx context.Context, r io.Reader) error {
	defer close(s.dataCh)
	buf := make([]byte, MaxData)
	for {
		n, err := r.Read(buf)
		if n > 0 {
			s.mu.Lock()
			for s.inflight+n > Window && s.failed == nil {
				s.senderCond.Wait()
			}
			failed := s.failed
			if failed == nil {
				s.inflight += n
			}
			s.mu.Unlock()
			if failed != nil {
				return nil
			}
			frame := make([]byte, 1+n)
			frame[0] = TypeData
			copy(frame[1:], buf[:n])
			select {
			case s.dataCh <- frame:
			case <-s.failedCh:
				return nil
			}
		}
		if errors.Is(err, io.EOF) {
			select {
			case s.dataCh <- []byte{TypeFin}:
			case <-s.failedCh:
			}
			return nil
		}
		if err != nil {
			if ctx.Err() != nil {
				return nil
			}
			return err
		}
	}
}

// reader dispatches records: DATA to the writer's queue, CREDIT to the sender. It keeps reading
// after the peer's FIN (CREDITs still arrive) until this side sent its own FIN.
func (s *splice) reader(ctx context.Context) error {
	for {
		rec, err := s.link.Recv(ctx)
		if err != nil {
			s.mu.Lock()
			done := s.peerFin && s.sentFin
			s.mu.Unlock()
			if done {
				return nil
			}
			return err
		}
		if len(rec) == 0 {
			return errProtocol
		}
		switch rec[0] {
		case TypeData:
			n := len(rec) - 1
			s.mu.Lock()
			if s.peerFin {
				s.mu.Unlock()
				return errProtocol
			}
			s.pending += n
			if s.pending > Window {
				s.mu.Unlock()
				return &relay.CloseError{Code: wire.CodeTimeout}
			}
			if n > 0 {
				s.queue = append(s.queue, rec[1:])
			}
			s.mu.Unlock()
			if n > 0 {
				s.wakeWriter()
			}
		case TypeFin:
			if len(rec) != 1 {
				return errProtocol
			}
			s.mu.Lock()
			if s.peerFin {
				s.mu.Unlock()
				return errProtocol
			}
			s.peerFin = true
			done := s.sentFin
			s.mu.Unlock()
			s.wakeWriter()
			if done {
				return nil
			}
		case TypeCredit:
			if len(rec) != 5 {
				return errProtocol
			}
			c := int(binary.LittleEndian.Uint32(rec[1:]))
			s.mu.Lock()
			if c > s.inflight {
				s.mu.Unlock()
				return errProtocol
			}
			s.inflight -= c
			s.mu.Unlock()
			s.senderCond.Broadcast()
		default:
			return errProtocol
		}
	}
}

// writer drains received DATA into w and credits what it consumed (immediately at CreditEvery,
// after CreditIdleFlush of receive-side idle, or on peer FIN).
func (s *splice) writer(w io.Writer, closeWrite func() error) error {
	consumed := 0
	var idleTimer Timer
	stopIdle := func() {
		if idleTimer != nil {
			idleTimer.Stop()
			idleTimer = nil
		}
	}
	defer stopIdle()
	defer s.finishCredits()

	for {
		s.mu.Lock()
		if s.failed != nil {
			s.mu.Unlock()
			return nil
		}
		if len(s.queue) > 0 {
			p := s.queue[0]
			s.queue[0] = nil
			s.queue = s.queue[1:]
			s.writing = true
			s.mu.Unlock()

			stopIdle()
			if _, err := w.Write(p); err != nil {
				return err
			}
			s.mu.Lock()
			s.writing = false
			s.mu.Unlock()
			consumed += len(p)
			if consumed >= CreditEvery {
				s.enqueueCredit(consumed)
				consumed = 0
			}
			continue
		}
		if s.peerFin {
			s.mu.Unlock()
			break
		}
		s.mu.Unlock()

		var idleCh <-chan struct{}
		if consumed > 0 {
			if idleTimer == nil {
				idleTimer = s.newTimer(s.idleFlush)
			}
			idleCh = idleTimer.C()
		}

		select {
		case <-s.failedCh:
			return nil
		case <-s.writerWake:
		case <-idleCh:
			idleTimer = nil
			if consumed > 0 {
				s.enqueueCredit(consumed)
				consumed = 0
			}
		}
	}

	stopIdle()
	if consumed > 0 {
		s.enqueueCredit(consumed)
	}
	s.finishCredits()
	if closeWrite != nil {
		return closeWrite()
	}
	return nil
}
