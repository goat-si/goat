// The paired host's memory and Dreaming settings for Settings > Memory > Configure (#5921): the live settings
// feed, the Dreaming consent providers, and one guarded writer. A write goes only to the client that is connected
// now, one at a time; a failure rejects so the screen shows it and the switch springs back.
import type {
  GOAT2_MEMORY_SETTINGS_METHODS as Goat2MemorySettingsMethods,
  Goat2DreamProvider,
  Goat2MemorySettings,
  Goat2MemorySettingsPatch,
  Goat2MemorySettingsState,
} from "@goat2/client-runtime/goat2/memory";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { useEffect, useLayoutEffect, useRef, useState } from "react";

import type { Goat2MemoryClient } from "../../connection/goat2RuntimeBridge";
import { runWithFinally } from "../../lib/asyncFinally";
import { useSafeGT } from "../../i18n/safeGT";
import type { MemoryV2Actions, MemoryV2DreamConsent, MemoryV2SettingsAccess } from "./MemoryV2Screen";

// The session's memory settings method names (@goat2/client-runtime/goat2/memory), typed against it. A value import
// would load that module's provider and usage code into this screen's module graph.
const GOAT2_MEMORY_SETTINGS_METHODS: typeof Goat2MemorySettingsMethods = {
  subscribe: "goat2.memory.subscribeSettings",
  update: "goat2.memory.updateSettings",
  dreamProviders: "goat2.memory.dreamProviders",
};

type Owned<T> = { readonly client: Goat2MemoryClient; readonly value: T };

export interface Goat2MemorySettingsControls {
  /** The host's current memory and Dreaming choices from its settings feed, or null until it answers. */
  readonly settings: Goat2MemorySettings | null;
  readonly actions: Pick<MemoryV2Actions, "onToggleMemory" | "onChangeRetention" | "onToggleL1Approval" | "onToggleDreamEnabled">;
  readonly dreamConsent: MemoryV2DreamConsent | null;
  readonly access: MemoryV2SettingsAccess;
}

export function useGoat2MemorySettings(input: {
  readonly client: Goat2MemoryClient | null;
  /** The memory screen is live on this client (connected, loaded, no error). */
  readonly online: boolean;
  readonly deviceLabel: string;
  readonly retryVersion: number;
}): Goat2MemorySettingsControls {
  const { client, online, deviceLabel, retryVersion } = input;
  const gt = useSafeGT();
  const [feed, setFeed] = useState<Owned<Goat2MemorySettingsState> | null>(null);
  const [feedFailed, setFeedFailed] = useState<Goat2MemoryClient | null>(null);
  // A null list means the host's providers are not known (still loading, or the read failed).
  const [providers, setProviders] = useState<Owned<readonly Goat2DreamProvider[] | null> | null>(null);
  const [busy, setBusy] = useState(false);
  // The one save in flight, for this client only; a reconnect forgets it so the new client can save.
  const inFlight = useRef<object | null>(null);
  const clientRef = useRef(client);
  const feedRef = useRef(feed);
  useLayoutEffect(() => {
    clientRef.current = client;
    feedRef.current = feed;
  }, [client, feed]);

  // oxlint-disable-next-line goat/react-effect-budget -- Own the host settings feed and abort it on retry, reconnect, or unmount.
  useEffect(() => {
    inFlight.current = null;
    setBusy(false);
    setFeedFailed(null);
    if (!client) return;
    let active = true;
    const abort = new AbortController();
    let received = false;
    const settings = Stream.suspend(() => client[GOAT2_MEMORY_SETTINGS_METHODS.subscribe]()).pipe(
      Stream.runForEach((value) => Effect.sync(() => {
        received = true;
        if (active) setFeed({ client, value });
      })),
    );
    void Effect.runPromise(settings, { signal: abort.signal }).then(
      () => {
        // A feed that ends before its first value never answers; say so instead of loading forever.
        if (active && !abort.signal.aborted && !received) setFeedFailed(client);
      },
      () => {
        if (active && !abort.signal.aborted) setFeedFailed(client);
      },
    );
    void Effect.runPromise(Effect.suspend(() => client[GOAT2_MEMORY_SETTINGS_METHODS.dreamProviders]()), { signal: abort.signal })
      .then((value) => {
        if (active) setProviders({ client, value });
      })
      .catch(() => {
        // Without the provider list the saved grants still show by id, so consent stays revocable.
        if (active) setProviders({ client, value: null });
      });
    return () => {
      active = false;
      abort.abort();
    };
  }, [client, retryVersion]);

  const current = feed !== null && feed.client === client ? feed.value : null;
  // A feed that failed, even after earlier values, may be stale: the controls go read-only until a retry.
  const failed = client !== null && feedFailed === client;
  const writable = online && client !== null && !failed && current?.state === "writable";
  const unavailableReason = !online || client === null
    ? gt("Reconnect this environment to change memory settings.")
    : failed
      ? gt("Memory settings could not be loaded from {device}.", { device: deviceLabel })
      : current === null
        ? gt("Loading memory settings from {device}…", { device: deviceLabel })
        : current.state === "outdated"
          ? gt("Update GOAT on {device} to change these settings from your phone.", { device: deviceLabel })
          : current.state === "no_permission"
            ? gt("This phone is not allowed to change settings on {device}.", { device: deviceLabel })
            : null;

  const save = async (patch: Goat2MemorySettingsPatch) => {
    const target = clientRef.current;
    if (!target || target !== client || !writable) {
      throw new Error(gt("Reconnect this environment to change memory settings."));
    }
    if (inFlight.current) throw new Error(gt("Another memory setting is still saving."));
    const request = {};
    inFlight.current = request;
    setBusy(true);
    await runWithFinally(
      async () => {
        await Effect.runPromise(target[GOAT2_MEMORY_SETTINGS_METHODS.update](patch));
        if (clientRef.current !== target) {
          throw new Error(gt("The connection changed before {device} confirmed the change.", { device: deviceLabel }));
        }
      },
      () => {
        if (inFlight.current !== request) return;
        inFlight.current = null;
        setBusy(false);
      },
    );
  };

  const actions: Goat2MemorySettingsControls["actions"] = writable
    ? {
        onToggleMemory: (enabled) => save({ memoryEnabled: enabled }),
        onChangeRetention: (retention) => save({ memoryEpisodicRetention: retention }),
        onToggleL1Approval: (requireApproval) => save({ memoryDreamRequireL1Approval: requireApproval }),
        onToggleDreamEnabled: (enabled) => save({ memoryDreamEnabled: enabled }),
      }
    : {};

  const providerList = providers !== null && providers.client === client ? providers.value : null;
  const dreamConsent: MemoryV2DreamConsent | null = current
    ? {
        providers: providerList,
        authorized: current.settings.dreamAuthorizedProviders,
        ...(writable
          ? {
              onSetConsent: (instanceId: string, allowed: boolean) => {
                // Build the next list from the latest feed, so a grant made elsewhere is kept.
                const latestFeed = feedRef.current;
                const latest = latestFeed !== null && latestFeed.client === client
                  ? latestFeed.value.settings.dreamAuthorizedProviders
                  : current.settings.dreamAuthorizedProviders;
                const next = allowed
                  ? [...new Set([...latest, instanceId])]
                  : latest.filter((id) => id !== instanceId);
                return save({ memoryDreamAuthorizedProviders: next });
              },
            }
          : {}),
      }
    : null;

  return { settings: current?.settings ?? null, actions, dreamConsent, access: { busy, unavailableReason } };
}

