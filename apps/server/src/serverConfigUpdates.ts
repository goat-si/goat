import type {
  AutomationHold as AutomationHoldState,
  EditorId,
  FileManagerRevealKind,
  ServerConfig as ClientServerConfig,
  ServerConfigStreamEvent,
  ServerDirectEndpoint,
  ServerPenClientEndpoint,
  ServerProvider,
  ServerWorktreeCheckoutHealth,
} from "@goat/contracts";
import { diffProviderStatuses } from "@goat/shared/providerStatusChanges";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";

import type * as ExternalLauncher from "./process/externalLauncher.ts";

/** Config the server learns after a client's first snapshot, folded back into later snapshots. */
const CONFIG_DISCOVERY_TIMEOUT = Duration.seconds(5);

const resolveDiscoveryForConfig = <A, E, R>(
  discovery: Effect.Effect<A, E, R>,
  onTimeout: () => A,
) =>
  discovery.pipe(
    Effect.timeoutOption(CONFIG_DISCOVERY_TIMEOUT),
    Effect.map(Option.getOrElse(onTimeout)),
  );

const resolveAvailableEditorsForConfig = <A, E, R>(
  discovery: Effect.Effect<ReadonlyArray<A>, E, R>,
) => resolveDiscoveryForConfig(discovery, () => []);

const resolveFileManagerRevealKindForConfig = <E, R>(
  discovery: Effect.Effect<FileManagerRevealKind | undefined, E, R>,
) => resolveDiscoveryForConfig(discovery, () => undefined);

export const resolveOpenDiscoveryForConfig = <T, D, E1, R1, E2, R2, E3, R3, E4, R4>(discovery: {
  readonly editors: Effect.Effect<ReadonlyArray<EditorId>, E1, R1>;
  readonly fileManagerRevealKind: Effect.Effect<FileManagerRevealKind | undefined, E2, R2>;
  readonly remoteOpenTargets: Effect.Effect<ReadonlyArray<T>, E3, R3>;
  readonly directEndpoints: Effect.Effect<ReadonlyArray<D>, E4, R4>;
}) =>
  Effect.all(
    {
      editorConfig: resolveAvailableEditorsForConfig(discovery.editors).pipe(
        Effect.flatMap((editors) =>
          resolveEditorConfig(
            editors,
            resolveFileManagerRevealKindForConfig(discovery.fileManagerRevealKind),
          ),
        ),
      ),
      remoteOpenTargets: resolveAvailableEditorsForConfig(discovery.remoteOpenTargets),
      directEndpoints: resolveAvailableEditorsForConfig(discovery.directEndpoints),
    },
    { concurrency: "unbounded" },
  ).pipe(Effect.map(({ editorConfig, ...endpoints }) => ({ ...editorConfig, ...endpoints })));

type EditorDiscovery = Pick<
  ExternalLauncher.ExternalLauncher["Service"],
  "resolveAvailableEditors" | "resolveFileManagerRevealKind"
>;

const resolveEditorConfig = Effect.fn("ws.resolveEditorConfig")(function* <E, R>(
  availableEditors: ReadonlyArray<EditorId>,
  revealKind: Effect.Effect<FileManagerRevealKind | undefined, E, R>,
) {
  const fileManagerRevealKind = availableEditors.includes("file-manager")
    ? yield* revealKind
    : undefined;
  return {
    availableEditors,
    ...(fileManagerRevealKind === undefined
      ? {}
      : {
          shellRevealInFileManager: true,
          shellRevealInFileManagerKind: fileManagerRevealKind,
        }),
  };
});

export const withLateEditorConfig = <E, R>(
  config: ClientServerConfig,
  liveUpdates: Stream.Stream<ServerConfigStreamEvent, E, R>,
  launcher: EditorDiscovery,
  /** Defender probe results that land after the snapshot; Windows servers only. */
  checkoutHealthChanges: Stream.Stream<ServerWorktreeCheckoutHealth> = Stream.empty,
  /** The automation hold's current state first, then each change; see AutomationHold. */
  automationHoldChanges: Stream.Stream<AutomationHoldState | null> = Stream.empty,
  lateEndpoints: Effect.Effect<ReadonlyArray<ServerDirectEndpoint>> = Effect.succeed(
    config.directEndpoints ?? [],
  ),
  lateTelemetryOverride?: Effect.Effect<"enabled" | "disabled" | undefined>,
  penClientEndpointChanges: Stream.Stream<ServerPenClientEndpoint | undefined> = Stream.empty,
) => {
  const lateEditorConfig = Stream.fromEffect(launcher.resolveAvailableEditors()).pipe(
    Stream.filter(
      (editors) =>
        editors.join() !== config.availableEditors.join() ||
        (editors.includes("file-manager") && config.shellRevealInFileManagerKind === undefined),
    ),
    // Unbounded so a slow shared probe can still update the snapshot.
    Stream.mapEffect((editors) =>
      resolveEditorConfig(editors, launcher.resolveFileManagerRevealKind()),
    ),
    Stream.filter(
      (editorConfig) =>
        editorConfig.availableEditors.join() !== config.availableEditors.join() ||
        editorConfig.shellRevealInFileManagerKind !== config.shellRevealInFileManagerKind,
    ),
    Stream.map((editorConfig) => ({ type: "editorsResolved" as const, editorConfig })),
  );
  const lateCheckoutHealth = checkoutHealthChanges.pipe(
    Stream.map((health) => ({ type: "checkoutHealthResolved" as const, health })),
  );
  const lateAutomationHold = automationHoldChanges.pipe(
    Stream.map((hold) => ({ type: "automationHoldResolved" as const, hold })),
  );
  const latePenClientEndpoint = penClientEndpointChanges.pipe(
    Stream.map((endpoint) => ({ type: "penClientEndpointResolved" as const, endpoint })),
  );

  return Stream.merge(
    liveUpdates,
    Stream.merge(
      Stream.fromEffect(lateEndpoints).pipe(
        Stream.catchCause(() => Stream.empty),
        Stream.map((endpoints) => ({ type: "directEndpointsResolved" as const, endpoints })),
      ),
      Stream.merge(
        (lateTelemetryOverride ? Stream.fromEffect(lateTelemetryOverride) : Stream.empty).pipe(
          Stream.map((override) => ({ type: "telemetryOverrideResolved" as const, override })),
        ),
        Stream.merge(
          lateEditorConfig,
          Stream.merge(lateCheckoutHealth, Stream.merge(lateAutomationHold, latePenClientEndpoint)),
        ),
      ),
    ),
  ).pipe(
    Stream.mapAccum(
      (): ClientServerConfig => config,
      (current, event): readonly [ClientServerConfig, ReadonlyArray<ServerConfigStreamEvent>] => {
        switch (event.type) {
          case "penClientEndpointResolved": {
            if (
              JSON.stringify(current.penClientEndpoint ?? null) ===
              JSON.stringify(event.endpoint ?? null)
            )
              return [current, []];
            const { penClientEndpoint: _prev, ...rest } = current;
            const next: ClientServerConfig =
              event.endpoint === undefined ? rest : { ...rest, penClientEndpoint: event.endpoint };
            return [next, [{ version: 1, type: "snapshot", config: next }]];
          }
          case "telemetryOverrideResolved": {
            if (current.observability.telemetryOverride === event.override) return [current, []];
            const next = {
              ...current,
              observability: { ...current.observability, telemetryOverride: event.override },
            };
            return [next, [{ version: 1, type: "snapshot", config: next }]];
          }
          case "directEndpointsResolved": {
            if (JSON.stringify(current.directEndpoints ?? []) === JSON.stringify(event.endpoints))
              return [current, []];
            const next = { ...current, directEndpoints: event.endpoints };
            return [next, [{ version: 1, type: "snapshot", config: next }]];
          }
          case "automationHoldResolved": {
            // A snapshot, so clients built before the field still apply it without a new event.
            if ((current.automationHold ?? null) === event.hold) return [current, []];
            const next = { ...current, automationHold: event.hold };
            return [next, [{ version: 1, type: "snapshot", config: next }]];
          }
          case "checkoutHealthResolved": {
            // Every client applies a snapshot, so this reaches ones built before the field.
            const same =
              current.worktreeCheckoutHealth?.defender === event.health.defender &&
              current.worktreeCheckoutHealth?.worktreesDirectory ===
                event.health.worktreesDirectory;
            if (same) return [current, []];
            const next = { ...current, worktreeCheckoutHealth: event.health };
            return [next, [{ version: 1, type: "snapshot", config: next }]];
          }
          case "editorsResolved": {
            const {
              availableEditors: _editors,
              shellRevealInFileManager: _reveal,
              shellRevealInFileManagerKind: _revealKind,
              ...rest
            } = current;
            const next = { ...rest, ...event.editorConfig };
            return [next, [{ version: 1, type: "snapshot", config: next }]];
          }
          case "keybindingsUpdated":
            return [{ ...current, ...event.payload }, [event]];
          case "providerStatuses":
            return [{ ...current, providers: event.payload.providers }, [event]];
          case "settingsUpdated":
            return [{ ...current, settings: event.payload.settings }, [event]];
          // Themes and usage-limit sources never ride in a snapshot; clients
          // carry their projected values across one.
          default:
            return [current, [event]];
        }
      },
    ),
  );
};

/** Replaces each full provider list with its changes since the list this subscriber last received. */
export const withProviderStatusChanges = <E, R>(
  events: Stream.Stream<ServerConfigStreamEvent, E, R>,
) =>
  events.pipe(
    Stream.mapAccum(
      (): ReadonlyArray<ServerProvider> => [],
      (
        sent,
        event,
      ): readonly [ReadonlyArray<ServerProvider>, ReadonlyArray<ServerConfigStreamEvent>] => {
        switch (event.type) {
          case "snapshot":
            return [event.config.providers, [event]];
          case "providerStatuses": {
            const payload = diffProviderStatuses(sent, event.payload.providers);
            return [
              event.payload.providers,
              payload === undefined ? [] : [{ version: 1, type: "providerStatusChanges", payload }],
            ];
          }
          default:
            return [sent, [event]];
        }
      },
    ),
  );
