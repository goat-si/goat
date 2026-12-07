package cli

import (
	"context"
	"encoding/xml"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/goat-si/goat/apps/pen/internal/state"
)

// launchdLabel and systemdUnit are the Pen 2 service names for this build's channel (state/names.go).
var (
	launchdLabel = state.LaunchdLabel()
	systemdUnit  = state.SystemdUnit()
)

// serviceMode picks systemd --user, launchd, a Windows logon task or none (a detached child). A
// non-default state directory never gets a service, so test and scratch homes cannot replace the real one.
func serviceMode(noService bool, st *state.Store) string {
	if serviceOptedOut(noService) {
		return "none"
	}
	switch serviceOS {
	case "linux":
		withUserBus()
		if serviceManagerFound("systemd") {
			return "systemd"
		}
	case "darwin":
		if serviceManagerFound("launchd") {
			return "launchd"
		}
	case "windows":
		return "task" // schtasks.exe ships with every Windows 10 and 11
	}
	return "none"
}

func serviceOptedOut(noService bool) bool {
	return noService || os.Getenv(state.Env("SERVICE")) == "none" || os.Getenv(state.HomeEnv()) != ""
}

// startNote is what goat2-pen up adds after a start that will not survive on its own: no service manager
// answered, or systemd stops the user's services at logout because lingering is off.
func startNote(mode string, noService bool) string {
	switch {
	case mode == "none" && !serviceOptedOut(noService) && serviceOS != "windows":
		exe, err := exePath()
		if err != nil {
			exe = "pen"
		}
		manager := map[string]string{"linux": "systemctl --user", "darwin": "launchctl"}[serviceOS]
		if manager == "" {
			manager = "none supported on " + serviceOS
		}
		// Another account's startup script (root's) would start another node from its own home.
		return "pen: no service manager answered (" + manager + "), so nothing starts Pen again if it stops or this machine restarts. Run " +
			shellQuote(exe) + " up at startup as this account (uid " + strconv.Itoa(os.Getuid()) + "), with its HOME, for example with the line @reboot " +
			strings.ReplaceAll(shellQuote(exe), "%", `\%`) + " up in its crontab -e" // cron reads an unescaped % as a newline
	case mode == "systemd":
		linger, err := output("loginctl", "show-user", strconv.Itoa(os.Getuid()), "--property=Linger", "--value")
		if err != nil || strings.TrimSpace(linger) != "no" {
			return "" // unknown without logind: say nothing rather than guess
		}
		// The uid, never a name: without cgo, os/user can fall back to a stale $USER.
		return "pen: lingering is off, so systemd stops Pen when your last session on this machine ends. Keep it running with: sudo loginctl enable-linger " + strconv.Itoa(os.Getuid())
	}
	return ""
}

// serviceManagerFound reports whether systemd --user or launchctl answers here (a variable for tests).
var serviceManagerFound = func(mode string) bool {
	if mode == "systemd" {
		cmd := exec.Command("systemctl", "--user", "show-environment")
		hideWindow(cmd)
		return cmd.Run() == nil
	}
	_, err := exec.LookPath("launchctl")
	return err == nil
}

func unitPath() string {
	h, _ := os.UserHomeDir()
	return filepath.Join(h, ".config", "systemd", "user", systemdUnit)
}

func plistPath() string {
	h, _ := os.UserHomeDir()
	return filepath.Join(h, "Library", "LaunchAgents", launchdLabel+".plist")
}

// installedService reports the service goat2-pen up installed, if any.
func installedService(st *state.Store) string {
	if os.Getenv(state.HomeEnv()) != "" {
		return "none"
	}
	if serviceOS == "windows" {
		if name, err := accountTaskName(); err == nil && run("schtasks", "/Query", "/TN", name) == nil {
			return "task"
		}
		return "none"
	}
	if _, err := os.Stat(unitPath()); err == nil && serviceOS == "linux" {
		return "systemd"
	}
	if _, err := os.Stat(plistPath()); err == nil && serviceOS == "darwin" {
		return "launchd"
	}
	return "none"
}

// exePath is this binary, symlinks resolved (a variable so tests can give another path).
var exePath = func() (string, error) {
	exe, err := os.Executable()
	if err != nil {
		return "", err
	}
	if p, err := filepath.EvalSymlinks(exe); err == nil {
		exe = p
	}
	return exe, nil
}

// render fills a service template with this executable's path and the home folder, escaped for
// the file it goes into: XML text in the launchd plist, systemd's quoted word in the unit.
func render(tmpl string, plist bool) (string, error) {
	exe, err := exePath()
	if err != nil {
		return "", err
	}
	h, _ := os.UserHomeDir()
	return fill(tmpl, plist, exe, h)
}

func fill(tmpl string, plist bool, exe, home string) (string, error) {
	bad := !utf8.ValidString(exe+home) || strings.ContainsFunc(exe+home, func(r rune) bool { return r < 0x20 || r == 0x7f })
	// systemd expands $ only in arguments: the executable path keeps $$ and is not found.
	if !plist && strings.Contains(exe, "$") {
		bad = true
	}
	if bad {
		return "", fmt.Errorf("cannot write a service that starts %q exactly (control characters, bytes that are not UTF-8, or $ in a systemd unit); install pen under a path without them", exe)
	}
	if plist {
		stateDir := filepath.Join(append([]string{home}, state.HomeDirParts()...)...)
		return strings.NewReplacer("__PEN__", xmlText(exe), "__LABEL__", xmlText(launchdLabel), "__STATE__", xmlText(stateDir)).Replace(tmpl), nil
	}
	return strings.ReplaceAll(tmpl, "%h/.local/bin/goat2-pen", systemdWord(exe)), nil
}

func xmlText(s string) string {
	var b strings.Builder
	xml.EscapeText(&b, []byte(s))
	return b.String()
}

// systemdWord quotes the ExecStart executable (systemd.service(5), "Command lines"): double quotes
// keep spaces in one word, and C-style escapes inside them give a literal backslash (\\) and quote
// (\"); systemd.unit(5), "Specifiers": %% is a literal %. A $ cannot be carried (fill refuses it).
func systemdWord(s string) string {
	return `"` + strings.NewReplacer(`\`, `\\`, `"`, `\"`, "%", "%%").Replace(s) + `"`
}

func writeFile(path, content string) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	return os.WriteFile(path, []byte(content), 0o644)
}

// serviceOS and run are variables so tests can drive the service paths without a service manager.
var serviceOS = runtime.GOOS

// userRuntimeRoot is a variable so tests can stand in for /run/user.
var userRuntimeRoot = "/run/user"

// withUserBus points systemctl --user at this user's manager when the session does not say where
// it is: a cloud console's command runner (dvb exec, cloud-init) has no XDG_RUNTIME_DIR, though
// with linger the manager runs.
func withUserBus() {
	if os.Getenv("XDG_RUNTIME_DIR") != "" {
		return
	}
	dir := filepath.Join(userRuntimeRoot, strconv.Itoa(os.Getuid()))
	if _, err := os.Stat(filepath.Join(dir, "bus")); err == nil {
		os.Setenv("XDG_RUNTIME_DIR", dir)
	}
}

// run runs a service manager command, ended (by its own process) after commandTimeout.
var run = func(name string, args ...string) error {
	ctx, cancel := context.WithTimeout(context.Background(), commandTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, name, args...)
	hideWindow(cmd)
	cmd.WaitDelay = time.Second
	out, err := cmd.CombinedOutput()
	if ctx.Err() != nil {
		return fmt.Errorf("%s %s: no answer within %v", name, strings.Join(args, " "), commandTimeout)
	}
	if err != nil {
		return fmt.Errorf("%s %s: %v: %s", name, strings.Join(args, " "), err, strings.TrimSpace(string(out)))
	}
	return nil
}

// output is run for a command whose answer pen reads.
var output = func(name string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), commandTimeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, name, args...)
	hideWindow(cmd)
	out, err := cmd.Output()
	return string(out), err
}

func guiDomain() string { return "gui/" + strconv.Itoa(os.Getuid()) }

func startService(mode string, st *state.Store) error {
	switch mode {
	case "systemd":
		unit, err := render(ServiceUnit, false)
		if err != nil {
			return err
		}
		if err := writeFile(unitPath(), unit); err != nil {
			return err
		}
		if err := run("systemctl", "--user", "daemon-reload"); err != nil {
			return err
		}
		if err := run("systemctl", "--user", "enable", "--now", systemdUnit); err != nil {
			return err
		}
	case "launchd":
		return startLaunchdService(st)
	case "task":
		if err := startTaskInTurn(st); err != nil { // goat2-pen up holds the task turn
			return err
		}
	}
	return waitControl(st)
}

func startLaunchdService(st *state.Store) error {
	plist, err := render(LaunchdPlist, true)
	if err != nil {
		return err
	}
	path := plistPath()
	if err := writeFile(path, plist); err != nil {
		return err
	}
	domain := guiDomain()
	target := domain + "/" + launchdLabel
	run("launchctl", "bootout", target)
	// goat2-pen leave disables the job; starting again re-enables it.
	if err := run("launchctl", "enable", target); err != nil {
		return err
	}
	if err := run("launchctl", "bootstrap", domain, path); err != nil {
		return err
	}
	// On macOS (especially over SSH), launchctl bootstrap with RunAtLoad intermittently
	// registers the job without spawning it. Plain kickstart (without -k) starts the job
	// immediately if not yet running and is a safe no-op if RunAtLoad already started it.
	if err := run("launchctl", "kickstart", target); err != nil {
		return fmt.Errorf("launchd service %s failed to kickstart (%w); check launchctl print %s and %s",
			target, err, target, st.Path("daemon.log"))
	}
	if err := waitControl(st); err != nil {
		return launchdStartError(target, st, err)
	}
	return nil
}

func launchdStartError(target string, st *state.Store, waitErr error) error {
	logPath := st.Path("daemon.log")
	out, printErr := output("launchctl", "print", target)
	if printErr != nil {
		detail := printErr.Error()
		var exitErr *exec.ExitError
		if errors.As(printErr, &exitErr) {
			if stderr := collapseLines(string(exitErr.Stderr)); stderr != "" {
				detail += ": " + stderr
			}
		}
		return fmt.Errorf("launchd service %s failed to start (%w; launchctl print failed: %s); check launchctl print %s, try launchctl kickstart %s, and see %s",
			target, waitErr, detail, target, target, logPath)
	}
	if summary := launchdPrintSummary(out); summary != "" {
		return fmt.Errorf("launchd service %s failed to start (%w; launchctl print: %s); check launchctl print %s, try launchctl kickstart %s, and see %s",
			target, waitErr, summary, target, target, logPath)
	}
	return fmt.Errorf("launchd service %s failed to start (%w); check launchctl print %s, try launchctl kickstart %s, and see %s",
		target, waitErr, target, target, logPath)
}

func collapseLines(s string) string {
	var parts []string
	for _, line := range strings.Split(s, "\n") {
		if t := strings.TrimSpace(line); t != "" {
			parts = append(parts, t)
		}
	}
	return strings.Join(parts, "; ")
}

// launchdPrintSummary extracts safe top-level status fields from `launchctl print <target>`
// output without reading nested coalition blocks or environment blocks.
func launchdPrintSummary(out string) string {
	var parts []string
	seen := map[string]bool{}
	depth := 0
	for _, raw := range strings.Split(out, "\n") {
		line := strings.TrimRight(raw, "\r")
		trimmed := strings.TrimSpace(line)
		if depth == 1 && strings.HasPrefix(line, "\t") && !strings.HasPrefix(line, "\t\t") {
			if k, v, ok := strings.Cut(trimmed, " = "); ok {
				switch k {
				case "state", "pid", "runs", "last exit code":
					if !seen[k] && v != "" {
						seen[k] = true
						parts = append(parts, k+" = "+v)
					}
				}
			}
		}
		if strings.HasSuffix(trimmed, "{") {
			depth++
		} else if trimmed == "}" && depth > 0 {
			depth--
		}
	}
	return strings.Join(parts, ", ")
}

func stopService(mode string, st *state.Store) error {
	switch mode {
	case "systemd":
		withUserBus()
		return run("systemctl", "--user", "stop", systemdUnit)
	case "launchd":
		return run("launchctl", "bootout", guiDomain()+"/"+launchdLabel)
	case "task":
		return stopTaskInTurn(st) // goat2-pen down holds the task turn
	}
	return nil
}

// removeService stops and disables the service, then deletes its file. disable --now stops a unit
// that an older install loaded with Restart=always, so it cannot loop on the left marker.
func removeService(mode string, st *state.Store) error {
	switch mode {
	case "systemd":
		withUserBus()
		run("systemctl", "--user", "disable", "--now", systemdUnit) // absent or already stopped is fine
		if err := os.Remove(unitPath()); err != nil && !os.IsNotExist(err) {
			return err
		}
		return run("systemctl", "--user", "daemon-reload")
	case "launchd":
		run("launchctl", "bootout", guiDomain()+"/"+launchdLabel) // the job may already be gone
		if err := os.Remove(plistPath()); err != nil && !os.IsNotExist(err) {
			return err
		}
	case "task":
		return removeTaskInTurn(st) // goat2-pen leave holds the task turn
	}
	return nil
}
