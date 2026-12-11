// The focused machine's appearance for the phone (devlog 2026-12-11 prompt themes, D8): read once, then every
// appearance_updated push; nothing from a host without host_status.appearanceReview or while disconnected. A
// person answers an agent theme review (Keep / Undo) or resets through goat2.appearanceAction.
import { useAtomValue } from "@effect/atom-react";
import type {
  MobileHostAppearance as ClientAppearanceSettings,
  MobileThemeAction as AppearanceThemeAction,
} from "../../../lib/hostAppearance";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { Atom } from "effect/reactivity";
import { useCallback, useEffect, useState } from "react";

import { environmentSession } from "../../../state/session";
import { focusedMachineIdAtom } from "../../../state/steadyShells";

type AppearanceClient = Partial<{
  "goat2.appearanceSupported": () => Effect.Effect<unknown, unknown>;
  "goat2.appearanceRead": () => Effect.Effect<unknown, unknown>;
  "goat2.appearanceUpdates": () => Stream.Stream<unknown, unknown>;
  "goat2.appearanceAction": (action: AppearanceThemeAction) => Effect.Effect<unknown, unknown>;
}>;

const NO_CONNECTION_ATOM = Atom.make(Option.none()).pipe(
  Atom.withLabel("mobile-host-appearance:no-connection"),
);

function readSettings(value: unknown): ClientAppearanceSettings | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as ClientAppearanceSettings)
    : null;
}

export interface HostAppearance {
  readonly settings: ClientAppearanceSettings | null;
  /** Sends Keep / Undo / Restore / Reset; false when the host is not there or refused it. */
  readonly act: (action: AppearanceThemeAction) => Promise<boolean>;
}

export function useHostAppearance(): HostAppearance {
  const environmentId = useAtomValue(focusedMachineIdAtom);
  const rpc = useAtomValue(
    environmentId === null
      ? NO_CONNECTION_ATOM
      : environmentSession.transportSessionValueAtom(environmentId),
  );
  const client = (Option.getOrNull(rpc as Option.Option<{ readonly client: unknown }>)?.client ??
    null) as AppearanceClient | null;
  const [state, setState] = useState<{
    readonly client: AppearanceClient;
    readonly settings: ClientAppearanceSettings | null;
  } | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Follow the live session client's appearance pushes.
  useEffect(() => {
    if (client === null) return;
    const supported = client["goat2.appearanceSupported"];
    const read = client["goat2.appearanceRead"];
    const updates = client["goat2.appearanceUpdates"];
    if (!supported || !read || !updates) return;
    const set = (value: unknown) =>
      Effect.sync(() => setState({ client, settings: readSettings(value) }));
    const program = supported().pipe(
      Effect.flatMap((ok) =>
        ok === true
          ? read().pipe(
              Effect.flatMap(set),
              Effect.flatMap(() => Stream.runForEach(updates(), set)),
            )
          : Effect.void,
      ),
      Effect.catch(() => Effect.void),
    );
    const fiber = Effect.runFork(program);
    return () => {
      Effect.runFork(Fiber.interrupt(fiber));
    };
  }, [client]);

  const act = useCallback(
    async (action: AppearanceThemeAction): Promise<boolean> => {
      const send = client?.["goat2.appearanceAction"];
      if (!client || !send) return false;
      return Effect.runPromise(
        send(action).pipe(
          Effect.map((value) => {
            const settings = readSettings(value);
            if (settings) setState({ client, settings });
            return settings !== null;
          }),
          Effect.catch(() => Effect.succeed(false)),
        ),
      );
    },
    [client],
  );

  return {
    settings: client !== null && state !== null && state.client === client ? state.settings : null,
    act,
  };
}
