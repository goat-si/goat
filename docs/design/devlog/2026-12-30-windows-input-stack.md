# Stack use of the Windows desktop input path

Base `3546bc7779a`, branch `fix/windows-input-stack-overflow`. A dev host ended with "tokio-rt-worker has overflowed its
stack" on the first desktop input, 11 of 11 times. With a 16 MiB worker stack the same steps passed.

The cause is frame size. There is no recursion: the stack was 40 frames deep at the overflow. An unoptimized build gives
every future that a function awaits its own stack slot, and `call_inner` awaits one per app method.

| Peak stack | Before | After |
| --- | --- | --- |
| `call_inner` frame, dev | 741,824 B | 118,496 B |
| Engine test, dev | 1,836 KiB | 996 KiB |
| Engine test, shipped release profile | 124 KiB | 108 KiB |

The engine test is `an_unattended_full_access_run_takes_the_foreground_but_a_secret_there_asks`. About 250 KiB of its dev
numbers is the test's own frame. The release row was measured on `f26310b5d57` without and with this change. A dev host
enters the engine at 303 KiB of its 2,048 KiB stack. Peaks are the lowest page Windows lists as touched in the thread's
own data, so they are exact to 4 KiB and need no overflow.

Decision: `on_heap` builds a step's future in a frame of its own and keeps it on the heap. It is used for the method
arms of `call_inner`, the driver lookup and start, and the two large input steps. A plain `Box::pin(self.step())` still builds the
future in the caller's frame first. The worker stack size stays as it is, because no measurement asks for more.

The shipped release build was not close to the limit, so this matters for dev hosts and for the Windows unit tests.

NOT RUN: a real input in a dev host with this change, a release build with `CARGO_PROFILE_RELEASE_LTO=false` as nightlies
use, Linux and macOS.
