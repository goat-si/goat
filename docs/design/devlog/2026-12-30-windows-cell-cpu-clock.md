# The CPU limit of a screen cell on Windows

A stretch of JavaScript between two host calls may use 60 ms. On Unix this is CPU time of the thread. Windows had no
thread clock in `CpuTimestamp`, so the same 60 ms counted as wall time, and any pause by Windows counted against the cell.
In a desktop run about 1 in 30 cells ended with "Synchronous CPU slice exceeded" before any input.

Windows now reads `GetThreadTimes`, and a slice ends when both the thread clock and the wall clock have passed 60 ms. The
limit is unchanged.

- `GetThreadTimes` moves in steps of 15.62 ms here. Alone it reported 60 ms after 52 to 59 ms. With the wall time it is 60.
- A thread that shares its core can be charged too much, by up to 28 ms in these runs.
- `QueryThreadCycleTime` is finer, but Microsoft says not to convert its cycles to time. It served only to check the numbers.

A harmless script of 26 ms was ended wrongly this often in 200 runs on 16 threads. Its real use rises to about 40 ms when
cores are shared.

| Busy threads | Wall time only | Thread clock and wall time |
| --- | --- | --- |
| 0 | 0 | 0 |
| 16 | 8 | 12, and 0 in a second run |
| 32 | 193 | 33, and 10 in a second run |

An endless loop still ends: at the slice, then at the wall deadline of the cell, which the same interrupt handler checks,
and last by the host, which kills the process when the deadline and its margin have passed. The last two do not use the
thread clock. With 32 busy threads, 20 endless loops ended at the slice after 82 to 203 ms. That is a measurement, and a
busier machine can take longer. If the thread clock ever went backwards, the slice would not end on time and the loop would
run until the wall deadline of the cell.

NOT RUN: the desktop run that showed the error, repeated with this change.
