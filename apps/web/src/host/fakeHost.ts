// Fake host for verification and the public prototype only (?fake=<scene> or no host configured in the
// browser prototype, marked "Demo" in the UI). It speaks the same frames as goat2-host
// (crates/goat2-contracts subscribe.rs) and implements the commands per docs/structure/30_wire.md. It never
// pretends an engine ran: a demo run answers that no engine is connected.
// The implementation lives in ./fake-host/ as a chain of layers (state, scenes, feeds, run command groups, dispatch);
// this file stays the public entry point.
import type { Transport } from "./transport.ts";
import { FakeHostDispatch } from "./fake-host/dispatch.ts";

export { FAKE_KEYBINDINGS_PATH, FAKE_TUI_PROGRAMS, type FakeOptions, type FakeThread, type FakeWorld } from "./fake-host/types.ts";
export { blankCard, defaultFakeHostSettings, item, line, redactAuthResponse, redactFrame } from "./fake-host/helpers.ts";

export class FakeHost extends FakeHostDispatch implements Transport {}

export { FAKE_BOARD_OWNER_THREAD_ID } from "./fake-host/boards.ts";
