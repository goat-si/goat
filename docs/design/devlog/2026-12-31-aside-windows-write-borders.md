# Aside on Windows: which call a result belongs to

## Goal
On Windows most results of parallel Aside calls were shown apart from their calls. The bridge should know the owner where the
CLI's output tells it, and never guess.

## Baseline & Audit Evidence
Baseline `ec31df495cc`. Measured on Windows 11 with a fake CLI that logs each write and a bridge that logs each read.

- A read of 8 KiB or more counted as a full pipe. All 802 reads ended at the end of a write, 146 of them 8 KiB or longer.
- Results written without a gap share a read, up to 7 writes in one. Node writes them one by one, the pipe joins them.
- The Aside CLI for Windows is a Node 26.15.1 program and prints a result with one `process.stderr.write` (program text).

## Decisions
- The pipe has room for one byte, so each write waits until the bridge has read it. No named pipe: it needs a name and access
  rights and gave the same rows.
- On Windows a read counts as full only when it fills the buffer of 128 KiB.
- Windows may treat the size as a hint. With a normal pipe and the new rule 212 of 315 rows are right and none is wrong.

## Verification
Release build, fake CLI with parallel calls, two runs with the same numbers. Wrong and lost are 0 everywhere.

| Part | Right before | Right now |
| --- | --- | --- |
| ordinary, 315 calls | 90 | 315 |
| hard, 323 calls, many with an owner that the text cannot tell | 95 | 124 |

The same on the pipe before and the new one, with Node 26.15.1, `fs.writeSync` and `process.stderr.write`:
- A result of 16 KiB and 1 MiB right before `process.exit()` arrives whole, 40 of 40.
- Bridge killed while the CLI writes, or while it waits in a write: the CLI is gone within 32 ms, 40 of 40.
- Cancel while the CLI writes without a pause: 40 of 40 turns end within 70 ms on the new pipe, no CLI is left.
- Bridge frozen for 3 s: the CLI waits, the turn ends. 20 of 20 rows right, 5 of 20 before.

On the new pipe: a write longer than the buffer keeps its doubt. The end mark returns when the reader is gone. Neither end is
inheritable, and 0 of 100 pipes were held by children started at the same moment.

An empty write does not end the reading (5 of 5 turns, final code).

### Another program that has the CLI's stderr
Programs of Git for Windows cut their writes to the room of a pipe, here into pieces of 2 bytes, and `bash` writes line by line. One
line " > text" of such a program could take the place of a result that is missing. The CLI prints the empty line and " > " in one
write, so a mark that is spread over two reads now puts the step in doubt. Fake CLI, 24 turns each, turns with a wrong row:

| Program, its line comes | Without the guard | With it |
| --- | --- | --- |
| `cat` or `bash`, only that line, before or after the own result | 24 | 0 |
| `cat`, after the own result and another line | 16 | 0 |
| `bash`, the same | 23 | 0 |

The rows are neutral then. The table with 315 and 124 stays the same. Recorded reads of the real CLI on macOS, replayed in review:
182 right, 28 neutral, 0 wrong, with and without the guard.

Still open, a wrong owner is possible when another program has the CLI's stderr and
- prints the empty line and the mark in one write,
- prints them in two writes that share a read. That is the usual case on macOS, so the guard helps on Windows only. A made-up case
  there gave 141 to 150 wrong turns of 150, as before this change.
- prints a mark without an empty line before the first result.

No turn of the real CLI is known to do that. By its program text it gives its stderr only to its updater and its command launcher,
not in `exec`.

- NOT RUN: the real CLI, and how often it prints results without a gap on Windows.
