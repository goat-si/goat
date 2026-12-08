//go:build unix

package cli

import (
	"io"
	"syscall"
	"time"

	"golang.org/x/sys/unix"
)

// readerCheckEvery is how often a pipe checks that something still reads its output.
const readerCheckEvery = 250 * time.Millisecond

// watchReader calls gone once nothing can read w any more: the read end of its pipe or the peer of its socket is
// closed (poll reports POLLERR on Linux, POLLHUP on macOS). That is how a pipe notices that the program which started
// it is gone without a signal (killed with SIGKILL, or a SIGHUP it inherited as ignored), while its stdin may still be
// open. A file, a terminal that stays open or /dev/null never reports it. stop ends the watch.
func watchReader(w io.Writer, gone func()) (stop func()) {
	sc, ok := w.(syscall.Conn)
	if !ok {
		return func() {}
	}
	raw, err := sc.SyscallConn()
	if err != nil {
		return func() {}
	}
	done := make(chan struct{})
	go func() {
		t := time.NewTicker(readerCheckEvery)
		defer t.Stop()
		for {
			select {
			case <-done:
				return
			case <-t.C:
			}
			if readerGone(raw) {
				gone()
				return
			}
		}
	}()
	return func() { close(done) }
}

// readerGone polls fd for writing without waiting; Control leaves the descriptor's blocking mode as it is.
func readerGone(raw syscall.RawConn) bool {
	var hup bool
	err := raw.Control(func(fd uintptr) {
		fds := []unix.PollFd{{Fd: int32(fd), Events: unix.POLLOUT}}
		if n, err := unix.Poll(fds, 0); err == nil && n == 1 {
			hup = fds[0].Revents&(unix.POLLHUP|unix.POLLERR) != 0
		}
	})
	return err == nil && hup
}
