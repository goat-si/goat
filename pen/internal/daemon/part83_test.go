package daemon

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

func TestWaitUntilWallNoticesAClockJumpWithinOneSlice(t *testing.T) {
	prev := wallSleepSlice
	wallSleepSlice = 15 * time.Millisecond
	t.Cleanup(func() { wallSleepSlice = prev })
	// time.Now carries a monotonic clock. The jump is wall-only, which is what remains
	// after wallTime strips that clock. A time.Unix start would hide a Sub that still
	// prefers the monotonic clock.
	start := time.Now()
	var calls int
	now := func() time.Time {
		calls++
		if calls >= 3 {
			return time.Unix(0, start.UnixNano()).Add(time.Hour)
		}
		return start
	}
	began := time.Now()
	got := waitUntilWall(context.Background(), time.Hour, now, nil, nil)
	if got != 3 {
		t.Fatalf("result %d", got)
	}
	if time.Since(began) > time.Second {
		t.Fatal("a wall-clock jump waited out the original hour")
	}
	deadline := wallTime(start).Add(time.Minute)
	if deadline.Sub(wallTime(time.Unix(0, start.UnixNano()).Add(time.Hour))) > 0 {
		t.Fatal("wallTime kept a monotonic reading across an hour of wall time")
	}
}

func TestRemoteCallerCannotLogoutUnbindOrSwitch(t *testing.T) {
	n := bootTestNode(t, "lockout", nil)
	for _, op := range []string{"account.logout", "account-unbind", "login-bind", "account.login"} {
		var reply map[string]any
		req := Request{Op: op, Caller: "remote"}
		if op == "login-bind" {
			req.Account = &mesh.Account{Sub: "remote-switch", LoginURL: "https://login.example"}
		}
		err := Call(n.st, req, &reply)
		if err == nil || !strings.Contains(err.Error(), "remote_self_lockout_blocked") {
			t.Fatalf("%s: %v", op, err)
		}
	}
	var reply map[string]any
	if err := Call(n.st, Request{Op: "account.logout", Caller: "local"}, &reply); err != nil {
		t.Fatalf("local logout: %v", err)
	}
}
