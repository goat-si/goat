# Line numbers in the macOS release symbols

The `goat2-host` symbols of the macOS release (`goat2-host-<commit>.dSYM.zip`) held function names and no source lines. The
cause is how kache links macOS programs. A link argument in `crates/goat2-host/build.rs` fixes it, and
`scripts/release/check-host-dsym.sh` now fails a release whose symbols have no lines. Baseline `2d0452f744fb`.

## Cause

- kache 2.4.0 adds `-oso_prefix <target>/release/` to every macOS program it may cache (`src/compiler/rustc.rs:717-780` in its
  source). The object paths in the debug map become `deps/...`. kache runs its own `dsymutil` from that folder, but only for
  `split-debuginfo=unpacked`.
- The release uses `split-debuginfo=packed`. rustc then runs `dsymutil` itself, from another folder, where `deps/...` does not
  exist. The build prints no error. The function names come from the program's symbol table, so they survive.
- kache adds no prefix when the link already has one.

Observed on a small program (one path dependency and `regex`), rustc 1.95.0, release settings of the macOS job:

| Build | Program, bytes | .dSYM, bytes | Line rows | Address of our function |
| --- | ---: | ---: | ---: | --- |
| Release settings | 1,599,808 | 651,422 | 0 | name only |
| Same, kache disabled | 1,599,808 | 5,824,446 | 79,012 | `main.rs:2` |
| Same, with our own `-oso_prefix` | 1,599,808 | 5,825,235 | 79,081 | `main.rs:2` |
| Fat LTO | 1,295,296 | 327,838 | 0 | name only |
| Fat LTO, with our own `-oso_prefix` | 1,295,296 | 5,102,701 | 70,324 | `main.rs:2` |

Not the cause: `strip` (the same without it), remapped paths, thin or fat LTO, objects restored from the cache, and the
unwind flags of the `goat2_release_unwind_tables` branch.

## Fix

`build.rs` passes `-Wl,-oso_prefix,/goat2-no-prefix/` to the `goat2-host` link when the target is macOS and
`GOAT2_KEEP_HOST_DSYM=1`, which only the macOS release job sets. The prefix matches no path, so the object paths stay whole.
Putting it in `RUSTFLAGS` would have changed the cache key of every crate.

`build-dev-app.sh` runs `check-host-dsym.sh` right after the build, before packaging. The check looks up `goat2_host::main`
and wants `main.rs:<line>`. Counting line rows is not enough: without cross-crate LTO the broken symbols still had 21,944 rows,
none of them for our function.

## The real host

One full build of `77b6ce0ab501` with this fix, compared with the build of the same commit and arguments from the same day.

| | Before | With the fix |
| --- | ---: | ---: |
| `goat2-host`, bytes | 301,378,864 | 301,378,864 |
| `dsymutil` for `goat2-host` | not measured | 518 s, one core, 4.7 GB of memory |
| Symbols, unpacked | not measured | 1,011,850,740 |
| Symbols, zip | 25,453,314 (published `20261226.4`) | 255,704,828 |

- The section sizes compared (code, constants, `__eh_frame`, exception tables) are the same. In the small program, 46 bytes
  differed. That fits the build ID and the signature over it.
- The program and its .dSYM have the same UUID. Of 92 addresses from a `sample` of the running host, 89 resolved to a file and
  line. The host answered `/health` with 200 and stopped with exit 0.
- The first version of the check failed this good build, because it found the `tracing` data of `main` before the function. It
  now matches the function only, and `scripts/test-release-dsym-cleanup.sh` covers that case.

## Cost and options

The macOS release job took 43 minutes for `20261226.4` and may take 120. Expect about 9 minutes more, measured on another Mac.
The kept artifact grows from about 25 MB to 256 MB per release for 90 days with thin LTO. The fat LTO lane reported 180 MB for
its build. Users download none of it.

- `line-directives-only` debug info halves the .dSYM of the small program but loses the line of our function.

The coordinator accepted this cost as a working assumption on 2026-12-27. The owner has not confirmed the artifact size and the
90 days yet.

## Follow-up

- **Parallel dsymutil.** `dsymutil --linker=parallel` might cut the 9 minutes, which run on one core today. On the small
  program it gave nearly the same line rows as the default (79,053 against 79,074), and that program is too small to compare
  times. rustc starts `dsymutil` itself and has no option for it, so the build would have to put its own `dsymutil` first on
  `PATH` or run it after the link. Before using it, compare time, memory and resolved lines on a real `goat2-host`.

## Fat LTO host without the fix

A fat LTO `goat2-host` of `b647ab1ddfa`, built in another lane without this fix, has the same defect: 0 line rows and 0 compile
units. Its DWARF file is 40 MB because it holds the symbol table (39,976,960 bytes). The debug segment is 4,096 bytes.

NOT RUN: `build-dev-app.sh` from start to finish, the release workflow, and a real host with fat LTO.
