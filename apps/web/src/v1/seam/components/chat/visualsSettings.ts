// Live subscription to HostSettings.visuals.allowCdn via HostClient.watchSettings,
// defaulting to false (Zero-Egress) when disconnected or rendered in isolated unit tests without HostProvider.
import type { HostSettings } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import type { HostClient } from "../../../../host/client";
import { useOptionalHostClient } from "../../../../host/HostProvider";

export const DEFAULT_VISUALS_ALLOW_CDN = false;

interface HostVisualsSettingsBridge {
  allowCdn: boolean;
  holdCount: number;
  stopWatch: (() => void) | null;
  readonly listeners: Set<() => void>;
  readonly getSnapshot: () => boolean;
  readonly subscribe: (listener: () => void) => () => void;
}

const hostVisualsBridges = new WeakMap<HostClient, HostVisualsSettingsBridge>();

function readAllowCdn(settings: HostSettings | null | undefined): boolean {
  return settings?.visuals?.allowCdn ?? DEFAULT_VISUALS_ALLOW_CDN;
}

function getOrCreateBridge(client: HostClient): HostVisualsSettingsBridge {
  const existing = hostVisualsBridges.get(client);
  if (existing) return existing;
  const listeners = new Set<() => void>();
  const bridge: HostVisualsSettingsBridge = {
    allowCdn: DEFAULT_VISUALS_ALLOW_CDN,
    holdCount: 0,
    stopWatch: null,
    listeners,
    getSnapshot: () => bridge.allowCdn,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      bridge.holdCount += 1;
      if (bridge.holdCount === 1 && typeof client.watchSettings === "function") {
        bridge.stopWatch = client.watchSettings((settings) => {
          if (settings === null) return;
          const next = readAllowCdn(settings);
          if (bridge.allowCdn === next) return;
          bridge.allowCdn = next;
          for (const cb of [...listeners]) cb();
        });
      }
      return () => {
        listeners.delete(listener);
        bridge.holdCount = Math.max(0, bridge.holdCount - 1);
        if (bridge.holdCount === 0 && bridge.stopWatch !== null) {
          const stop = bridge.stopWatch;
          bridge.stopWatch = null;
          stop();
        }
      };
    },
  };
  hostVisualsBridges.set(client, bridge);
  return bridge;
}

const noopSubscribe = () => () => {};
const getDefaultSnapshot = () => DEFAULT_VISUALS_ALLOW_CDN;

export function useVisualsAllowCdn(): boolean {
  const client = useOptionalHostClient();
  const bridge = client ? getOrCreateBridge(client) : null;
  return useSyncExternalStore(
    bridge ? bridge.subscribe : noopSubscribe,
    bridge ? bridge.getSnapshot : getDefaultSnapshot,
    getDefaultSnapshot,
  );
}
