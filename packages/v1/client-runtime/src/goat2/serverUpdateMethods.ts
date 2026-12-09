import * as Effect from "effect/Effect";
import type { CommandBody } from "./frames.ts";
import { Goat2CommandError, type makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

/** This host's own server or app update, asked of the host itself (`fleet_update_check` pinned to it). */
export const GOAT2_SERVER_UPDATE_CHECK_METHOD = "goat2.serverUpdateCheck" as const;

export interface Goat2ServerUpdateCheck {
  /** False when this host cannot answer a phone (an older host refuses the command): nothing is known. */
  readonly supported: boolean;
  readonly currentVersion: string | null;
  /** The newer release the host would install, or null when it is up to date (or unsupported). */
  readonly availableVersion: string | null;
}

interface FleetServerEntry {
  readonly isLocal?: boolean;
  readonly currentVersion?: string;
  readonly availableVersion?: string;
  readonly updateAvailable?: boolean;
}

// Hosts before the phone could ask refuse the frame (not_authorized) or do not know it (bad_frame).
const UNSUPPORTED_REASONS = new Set(["not_authorized", "bad_frame", "unknown_frame"]);

/**
 * Asks the connected host, over the authenticated phone socket, whether its own server or app has an update
 * (#4771): the phone never reads public release pages for this and never asks one host about another machine.
 */
export function checkGoat2ServerUpdate(wire: Pick<Wire, "command">): Effect.Effect<Goat2ServerUpdateCheck, unknown> {
  // Server and app versions only: the phone shows no runtime rows, so the host probes none.
  const body = { type: "fleet_update_check", hosts: ["local"], includeRuntimes: false } as unknown as CommandBody;
  return wire.command(body).pipe(
    Effect.map((value) => {
      const result = (value as { readonly fleetUpdateCheck?: { readonly appAndServers?: readonly FleetServerEntry[] } } | undefined)
        ?.fleetUpdateCheck;
      const local = result?.appAndServers?.find((entry) => entry.isLocal === true);
      return {
        supported: result !== undefined,
        currentVersion: local?.currentVersion ?? null,
        availableVersion: local?.updateAvailable === true ? (local.availableVersion ?? null) : null,
      } satisfies Goat2ServerUpdateCheck;
    }),
    Effect.catchIf(
      (error): error is Goat2CommandError => error instanceof Goat2CommandError && UNSUPPORTED_REASONS.has(error.reason),
      () => Effect.succeed<Goat2ServerUpdateCheck>({ supported: false, currentVersion: null, availableVersion: null }),
    ),
  );
}

export const registerGoat2ServerUpdateMethods = () => ({
  [GOAT2_SERVER_UPDATE_CHECK_METHOD]: (wire: Wire) => checkGoat2ServerUpdate(wire),
});
