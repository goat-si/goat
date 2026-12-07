// The provider order state (goat-si/goat#4257): what shows between a save and the host's frames.
import { describe, expect, it } from "vitest";
import type { HostSettings } from "@goat2/contracts-rs";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { providerOrderReducer } from "./providerOrder.ts";

const frame = (order: string[] | undefined) =>
  ({ type: "frame", key: "local", settings: { ...DEFAULT_HOST_SETTINGS, providerOrder: order } as HostSettings }) as const;
const shown = (state: ReturnType<typeof providerOrderReducer>) => state.pending?.order ?? state.live?.order ?? [];

describe("provider order state", () => {
  it("drops the saved order once the host carries it, so a later outside change back to the old order shows", () => {
    let state = providerOrderReducer({ live: null, pending: null }, frame(["a", "b"]));
    state = providerOrderReducer(state, { type: "saved", key: "local", order: ["b", "a"] });
    expect(shown(state)).toEqual(["b", "a"]);
    state = providerOrderReducer(state, frame(["a", "b"])); // an unrelated settings frame
    expect(shown(state)).toEqual(["b", "a"]);
    state = providerOrderReducer(state, frame(["b", "a"]));
    expect(state.pending).toBeNull();
    state = providerOrderReducer(state, frame(["a", "b"]));
    expect(shown(state)).toEqual(["a", "b"]);
  });

  it("marks a host without the setting and forgets everything when the feed goes away", () => {
    let state = providerOrderReducer({ live: null, pending: null }, frame(undefined));
    expect(state.live).toEqual({ key: "local", order: null });
    state = providerOrderReducer(state, { type: "frame", key: "local", settings: null });
    expect(state).toEqual({ live: null, pending: null });
  });

  it("puts the host's order back when the newest save is refused", () => {
    let state = providerOrderReducer({ live: null, pending: null }, frame(["a", "b"]));
    const sent = ["b", "a"];
    state = providerOrderReducer(state, { type: "saved", key: "local", order: sent });
    state = providerOrderReducer(state, { type: "refused", order: sent });
    expect(shown(state)).toEqual(["a", "b"]);
  });

  it("settles when a refused move is followed by a move back to the host's order", () => {
    let state = providerOrderReducer({ live: null, pending: null }, frame(["a", "b"]));
    const refused = ["b", "a"];
    state = providerOrderReducer(state, { type: "saved", key: "local", order: refused });
    state = providerOrderReducer(state, { type: "saved", key: "local", order: ["a", "b"] });
    state = providerOrderReducer(state, { type: "refused", order: refused });
    state = providerOrderReducer(state, frame(["a", "b"]));
    expect(state.pending).toBeNull();
    // Another window then picks the refused order: it shows.
    state = providerOrderReducer(state, frame(["b", "a"]));
    expect(shown(state)).toEqual(["b", "a"]);
  });
});
