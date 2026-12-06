# P7 host events

## S2b: run-fenced stall Stop

The client half belongs to `goat2_p7_bot_screens`. `GOAT2_BOT_WATCHDOG` is on by default since
Wave 6 (`HostOptions::bot_watchdog`); with the kill switch (`0`, `false`, `off`, `no`) the host
advertises no `botStallStop` and refuses the command with `not_available`. A Stop already in flight is acknowledged without a second engine interrupt.

R1 red-first on merged base `d4ae95782`: `cargo test -p goat2-host-core --lib work_stall_stop`
reported 4 passed and 2 failed: the held fake recorded **2** interrupts instead of 1, and the off
switch returned `thread_not_found` instead of `not_available` (`/tmp/goat2-s2b-r1-red.log`).

The watchdog Stop command must check the notified run and quiet stretch, and the worker actor must
fence the stop by run ID. Remote routing is future work: stall notices and rows will need the
worker's `MachineRef` so Stop can reach its owning host.

The actor's ledger and run check accepts the Stop. Subsequent Wait or progress in that same run
does not cancel the accepted Stop. After the screen fence, the actor checks the run ID again before
applying Stop; a finished or replaced run is refused.

The actor awaits each mailbox handler before receiving the next message, so a run cannot end and
another start inside the accepted Stop handler. The live race is before that handler receives the
command: the worker can advance after the command's ledger precheck and before the actor checks it.

Red-first: with a temporary test mutation that bypassed the ledger/run checks and acknowledged Stop
without interrupting, `cargo test -p goat2-host-core --lib work_stall_stop` failed all five scenarios
(0 passed, 5 failed). A second red run of the waited-stretch case checked the command refusal after
Wait (0 passed, 1 failed). The mutation was then removed. Logs: `/tmp/goat2-s2b-behavior-red.log`
and `/tmp/goat2-s2b-wait-red.log` on the lane host.

```text
work_stall_stop_interrupts_the_current_worker_run ... FAILED (turn was not interrupted)
work_stall_stop_refuses_replacement_run ... FAILED (old request was accepted)
work_stall_stop_race_refuses_replacement_run ... FAILED (old request was accepted)
work_stall_stop_only_accepts_unwaited_current_stretch ... FAILED (waited request was accepted)
work_stall_stop_rejects_when_watchdog_is_off ... FAILED (request was accepted)
```
