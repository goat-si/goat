package daemon

import (
	"context"
	"time"
)

// wallSleepSlice is how often a wait re-reads the wall clock. A laptop sleep pauses the
// monotonic timer; the next slice sees the jump and a ticket that expired during the sleep renews.
var wallSleepSlice = 5 * time.Second

// waitUntilWall waits until the wall clock has advanced by delay, in slices of wallSleepSlice.
// 0: ctx ended. 1: ch1. 2: ch2. 3: the delay elapsed.
func waitUntilWall(ctx context.Context, delay time.Duration, now func() time.Time, ch1, ch2 <-chan struct{}) int {
	if delay < 0 {
		delay = 0
	}
	deadline := now().Add(delay)
	for {
		remain := deadline.Sub(now())
		if remain <= 0 {
			return 3
		}
		slice := remain
		if slice > wallSleepSlice {
			slice = wallSleepSlice
		}
		t := time.NewTimer(slice)
		select {
		case <-ctx.Done():
			t.Stop()
			return 0
		case <-ch1:
			t.Stop()
			return 1
		case <-ch2:
			t.Stop()
			return 2
		case <-t.C:
		}
	}
}
