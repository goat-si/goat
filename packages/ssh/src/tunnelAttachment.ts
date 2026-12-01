import type { DesktopSshEnvironmentTarget } from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import { targetConnectionKey } from "./command.ts";
import type { SshTunnelEntry } from "./tunnel.ts";

/** In-memory active local forward and attachment queries; never spawns ssh or acquires locks. */
export const makeTunnelAttachmentQueries = (state: {
  readonly isClosed: () => boolean;
  readonly resolvedTargets: ReadonlyMap<string, DesktopSshEnvironmentTarget>;
  readonly tunnels: ReadonlyMap<string, SshTunnelEntry>;
  readonly appServerRefusals: ReadonlyMap<string, number>;
}) => {
  const attachedServerKind = Effect.fn("ssh/tunnel.attachedServerKind")(function* (
    target: DesktopSshEnvironmentTarget,
  ) {
    const key = targetConnectionKey(
      state.resolvedTargets.get(targetConnectionKey(target)) ?? target,
    );
    const kind = state.tunnels.get(key)?.remoteServerKind ?? null;
    if (kind !== null) return kind;
    // A refused app server is skipped until the refusal ends, so the managed one serves meanwhile.
    return (state.appServerRefusals.get(key) ?? 0) > (yield* Clock.currentTimeMillis)
      ? ("managed" as const)
      : null;
  });

  const activeEndpoint = Effect.fn("ssh/tunnel.activeEndpoint")(function* (
    target: DesktopSshEnvironmentTarget,
  ) {
    if (state.isClosed()) return undefined;
    const key = targetConnectionKey(
      state.resolvedTargets.get(targetConnectionKey(target)) ?? target,
    );
    const entry = state.tunnels.get(key);
    if (
      entry === undefined ||
      entry.attachmentInvalidated === true ||
      entry.uncertainDrain === true
    ) {
      return undefined;
    }
    const running = yield* entry.process.isRunning.pipe(Effect.orElseSucceed(() => false));
    if (!running || state.tunnels.get(key) !== entry) return undefined;
    return { httpBaseUrl: entry.httpBaseUrl, wsBaseUrl: entry.wsBaseUrl };
  });

  return { attachedServerKind, activeEndpoint };
};

/**
 * How a status read publishes a live runtime. One this app does not own is served only with
 * verified binary signals, and a served one whose forward points elsewhere is stale.
 */
export function admitLive(
  entry: SshTunnelEntry | undefined,
  live: {
    readonly liveOwned?: boolean | undefined;
    readonly livePort?: number | undefined;
    readonly liveVersion?: string | undefined;
    readonly blocked: boolean;
    readonly compatible: boolean;
    readonly binaryVerified: boolean;
    readonly order: number | undefined;
  },
) {
  const unowned = live.liveOwned !== true;
  const restricted = !live.binaryVerified && (live.blocked || unowned);
  const newerBuild = live.order !== undefined && live.order > 0;
  const moved =
    entry !== undefined &&
    (entry.remotePort !== live.livePort || entry.selectedRuntime.version !== live.liveVersion);
  return {
    restricted,
    /** This app cannot move it, so no archive retry or acquisition failure applies. */
    unreplaceable: restricted || (live.binaryVerified && (unowned || newerBuild)),
    explainsUpdate: !restricted && live.blocked && (live.order === undefined || live.order < 0),
    newer: newerBuild && !live.compatible,
    staleEntry: !restricted && unowned && moved ? entry : undefined,
  };
}
