// The phone's appearance methods (devlog 2026-12-11 prompt themes, D8): read the host's appearance, follow its
// pushes, and answer an agent theme review. The host allows these to a phone only with orchestration:read (read,
// push) and settings:write (themeAction), and only when it advertises host_status.appearanceReview.
import type { AppearanceThemeAction, ClientAppearanceSettings } from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { Goat2WireError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export const GOAT2_APPEARANCE_METHODS = {
  /** Whether the paired host serves the phone appearance (host_status.appearanceReview). */
  supported: "goat2.appearanceSupported",
  read: "goat2.appearanceRead",
  /**
   * The appearance now and on every change, once the host advertises appearanceReview: subscribed before the first
   * read, so a change during the read is never missed (a push that differs from the answer means read again).
   */
  updates: "goat2.appearanceUpdates",
  /** Keep / Undo / Restore / Reset (update_appearance themeAction only). */
  action: "goat2.appearanceAction",
} as const;

function appearanceOf(value: unknown): Effect.Effect<ClientAppearanceSettings, Goat2WireError> {
  const appearance = (value as { readonly appearance?: unknown } | null | undefined)?.appearance;
  return appearance !== null && typeof appearance === "object" && !Array.isArray(appearance)
    ? Effect.succeed(appearance as ClientAppearanceSettings)
    : Effect.fail(new Goat2WireError({ message: "Host did not return appearance" }));
}

export function readGoat2Appearance(wire: Wire) {
  return wire.command({ type: "read_appearance" }).pipe(Effect.flatMap(appearanceOf));
}

export function goat2AppearanceUpdates(wire: Wire) {
  return wire.appearanceUpdates.pipe(Stream.map((frame) => frame.appearance));
}

const sameAppearance = (a: ClientAppearanceSettings, b: ClientAppearanceSettings) =>
  JSON.stringify(a) === JSON.stringify(b);

/** The phone's appearance feed (see GOAT2_APPEARANCE_METHODS.updates). */
export function goat2AppearanceFeed(wire: Wire) {
  return Stream.callback<ClientAppearanceSettings, unknown>((queue) =>
    Effect.gen(function* () {
      yield* wire.appearanceReady;
      let reading = true;
      let pushedDuringRead: ClientAppearanceSettings | null = null;
      const stop = wire.onAppearanceUpdate(
        (frame) => {
          if (reading) pushedDuringRead = frame.appearance;
          else Queue.offerUnsafe(queue, frame.appearance);
        },
        (error) => Queue.failCauseUnsafe(queue, Cause.fail(error)),
      );
      yield* Effect.addFinalizer(() => Effect.sync(stop));
      let value = yield* readGoat2Appearance(wire);
      // A push that landed during the read may be newer than the answer: read again until they agree.
      while (pushedDuringRead !== null && !sameAppearance(pushedDuringRead, value)) {
        pushedDuringRead = null;
        value = yield* readGoat2Appearance(wire);
      }
      reading = false;
      Queue.offerUnsafe(queue, value);
    }),
    { bufferSize: Infinity },
  );
}

export function sendGoat2AppearanceAction(wire: Wire, action: AppearanceThemeAction) {
  return wire.command({ type: "update_appearance", themeAction: action }).pipe(Effect.flatMap(appearanceOf));
}

export const registerGoat2AppearanceMethods = () => ({
  [GOAT2_APPEARANCE_METHODS.supported]: (wire: Wire) => Effect.sync(() => wire.appearanceReview()),
  [GOAT2_APPEARANCE_METHODS.read]: (wire: Wire) => readGoat2Appearance(wire),
  [GOAT2_APPEARANCE_METHODS.updates]: (wire: Wire) => goat2AppearanceFeed(wire),
  [GOAT2_APPEARANCE_METHODS.action]: (wire: Wire, input: unknown) =>
    sendGoat2AppearanceAction(wire, input as AppearanceThemeAction),
});
