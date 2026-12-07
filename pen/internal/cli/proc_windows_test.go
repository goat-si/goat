package cli

import (
	"os"
	"os/exec"
	"syscall"
	"testing"

	"golang.org/x/sys/windows"
)

func TestStartDetachedCmdHidesConsoleAndRetriesBreakaway(t *testing.T) {
	ready, err := os.CreateTemp(t.TempDir(), "ready")
	if err != nil {
		t.Fatal(err)
	}
	defer ready.Close()
	var attempts int
	err = startDetachedCmd(func() *exec.Cmd { return exec.Command("unused") }, ready, func(cmd *exec.Cmd) error {
		attempts++
		attr := cmd.SysProcAttr
		want := uint32(windows.CREATE_NO_WINDOW | windows.CREATE_NEW_PROCESS_GROUP)
		if attempts == 1 {
			want |= windows.CREATE_BREAKAWAY_FROM_JOB
		}
		if attr.CreationFlags != want || !attr.HideWindow || len(attr.AdditionalInheritedHandles) != 1 || attr.AdditionalInheritedHandles[0] != syscall.Handle(ready.Fd()) {
			t.Fatalf("unexpected process attributes: %+v", attr)
		}
		if attempts == 1 {
			return windows.ERROR_ACCESS_DENIED
		}
		return nil
	})
	if err != nil || attempts != 2 {
		t.Fatalf("got error %v after %d attempts", err, attempts)
	}
}
