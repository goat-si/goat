# Windows: hung windows, browser starts and network paths

## Goal

On Windows, computer use answers fast when an app hangs, a browser that never gets ready ends on time, and no sandbox path
reaches a network share or a whole drive.

## Baseline & Audit Evidence

Baseline 33da927b80d256ca04b77491354ffe38920ca47f, observed on Windows 11.

- Nothing asked a window whether it still takes messages. A read or click on a hung window kept the driver, and every call behind
  it, until the call's deadline, and came back as "unknown_outcome".
- The browser was started on the async task itself, without a limit. Waiting for its port and connecting could end 2.5 seconds
  after the deadline (crates/goat2-host-screen/src/direct_cdp/process.rs).
- The path checks refused only the share IPC$. "//server/share" and "/proc/cygdrive/c" passed as Unix paths. The workspace's
  repository was looked up before the policy checked the path.

## Decisions

- One WM_NULL waits 250 ms. A window may stay silent for 2 seconds, so that an app that is only busy is not refused. When Windows
  already calls the app hung, the refusal comes at once.
- The check sits in the driver call, so reads, waits, live view and saved secrets have it too. Inputs name their window under
  "target" or not at all, so the engine asks about the bound window itself, before the cursor moves. Stop ends the wait.
- The code is "window_not_responding" with nothing sent, and the way on is to try again. A window that is gone or may not be sent
  to is left to the driver.
- Waiting for a window to close is not refused, because apps often hang while they close.
- 25 seconds cover the start of the process, its port, the connection and the first command. The time to connect to a port that
  is only written in the profile folder is now part of that. Other systems keep 30 seconds, but nothing is added after it.
- Windows cannot call off the start of a process, so a start that is still under way at the deadline ends by itself and is ended
  there. The process joins its kill-on-close job before it runs. A start that has not begun by then does not happen.
- The hung check asks about the live window behind a handle, as the privilege check does, even when another process owns it by
  now. Leaving that window to the driver would let it wait there. The refusal can then name the wrong reason, and nothing is sent.
- Shares and Git Bash drives are refused by their text, before anything looks them up. The policy checks do so on every system.
  Program and PATH checks refuse two leading slashes on Windows only, where they name a server.
- The workspace's ".git" file can name a folder on a server, and a script can write that file. What it names is checked before it
  is looked up, and so are the extra folders and the repository's root.

## Verification Proofs

Each new regression test failed on the baseline and passes now. The windows are real ones whose thread stops taking messages, and
the browser is a batch file with a child of its own.

| Case | Before | Now |
| --- | --- | --- |
| Read or click on a hung window | 8 s (the call's deadline), unknown_outcome | about 2 s, window_not_responding, driver not asked |
| Browser that never gets ready, caller waits 45 s | 45.0 s | 25.0 s, no process or profile left |
| Port that takes the connection and says nothing | 2.0 s after the deadline | at the deadline |

NOT RUN: Linux and macOS builds and tests, a hung app in the packaged GOAT app, and an NTLM capture on a real server.

## Open Gaps

- A link inside an allowed folder can still lead to a share. The checks read the path's text and do not follow links.
- A drive letter mapped to a share counts as a drive.
