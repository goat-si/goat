// The paired host's remote live access, read-only on the phone (owner 2026-12-09, opt-out; devlog
// docs/design/devlog/2026-12-09-live-access-opt-out-s1-s2-s10.md). A paired phone can neither change
// HostSettings.remoteLiveAccess (update_settings is LocalUiOnly on the phone socket) nor read another
// machine's settings, so this reads only the paired host's own modes, from its settings feed. The method name, the
// capability and the normalization are @goat2/client/remote-live-access.
import {
  GOAT2_LIVE_ACCESS_CAPABILITY,
  GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD,
  normalizeGoat2RemoteLiveAccess,
  sameGoat2RemoteLiveAccess,
  type Goat2RemoteLiveAccessState,
} from "@goat2/client/remote-live-access";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import type { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

/** The paired host's remote live access: one answer for an outdated host, every change for a current one. */
export function subscribeGoat2RemoteLiveAccess(wire: Wire): Stream.Stream<Goat2RemoteLiveAccessState, unknown> {
  return Stream.unwrap(
    wire.hello.pipe(
      Effect.map((hello) =>
        hello.hello.capabilities.includes(GOAT2_LIVE_ACCESS_CAPABILITY)
          ? wire.subscribe({ type: "subscribe_settings" }).pipe(
              Stream.filter((frame) => frame.type === "settings"),
              Stream.map(
                (frame): Goat2RemoteLiveAccessState => ({
                  state: "supported",
                  access: normalizeGoat2RemoteLiveAccess(
                    frame.type === "settings" ? frame.settings.remoteLiveAccess : undefined,
                  ),
                }),
              ),
              Stream.changesWith(sameGoat2RemoteLiveAccess),
            )
          : Stream.succeed<Goat2RemoteLiveAccessState>({ state: "outdated" }),
      ),
    ),
  );
}

export const registerGoat2RemoteLiveAccessMethods = () => ({
  [GOAT2_SUBSCRIBE_REMOTE_LIVE_ACCESS_METHOD]: (wire: Wire) => subscribeGoat2RemoteLiveAccess(wire),
});
