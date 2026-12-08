// GOAT 2 host launcher: the executable of the nested background-only "<App> Host.app" (macOS only).
//
// macOS 27 gives a program without an app bundle of its own (Playwright's chrome-headless-shell, a CLI
// that touches AppKit) the LaunchServices identity of its nearest registered ancestor process. When the app
// started goat2-host directly that was the app, so headless browsers started by agents flashed a second
// app icon in the Dock. This launcher checks in with LaunchServices as Host.app (LSBackgroundOnly: no Dock
// tile, no menu bar) and then execs the program it was given in place. The pid keeps the registration, so
// everything the host starts later registers under this background helper instead.
//
// exec keeps what the desktop app relies on: the same pid (exit code, stdin and process group for
// HostSupervisor), the host's own path and code signature, and the app as responsible process (TCC).
// Usage: "<App> Host" <program> [arguments...]   (apps/desktop/src/backend/hostLaunch.ts)
import AppKit
import Darwin

let arguments = CommandLine.arguments
guard arguments.count >= 2 else {
  FileHandle.standardError.write(Data("usage: <launcher> <program> [arguments...]\n".utf8))
  exit(64)
}

// Registers this process with LaunchServices under Host.app; .prohibited matches LSBackgroundOnly.
_ = NSApplication.shared
NSApp.setActivationPolicy(.prohibited)

var argv: [UnsafeMutablePointer<CChar>?] = arguments.dropFirst().map { strdup($0) }
argv.append(nil)
execv(arguments[1], argv)
let failure = String(cString: strerror(errno))
FileHandle.standardError.write(Data("GOAT host launcher: cannot start \(arguments[1]): \(failure)\n".utf8))
exit(127)
