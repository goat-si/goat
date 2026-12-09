//go:build !windows

package daemon

import "os/exec"

// hideWindow is for Windows only.
func hideWindow(*exec.Cmd) {}
