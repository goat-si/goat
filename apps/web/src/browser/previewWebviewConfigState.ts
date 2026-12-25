// Seam (P3-B slice 1): replaces v1 apps/web/src/browser/previewWebviewConfigState.ts @916b5ccc1b2 (95 lines).
// v1 loads the guest <webview> configuration from bridge.getPreviewConfig through an Effect Atom family (stale 5 min,
// idle TTL 10 min, keyed by environment + profile). GOAT 2's preload answers the same call (window.goat2Desktop.preview,
// partition "persist:goat2-browser", v1 PREVIEW_WEBVIEW_PREFERENCES) without preloadUrl, because the desktop forces the
// guest preload in will-attach-webview; the hook fills v1's `preloadUrl: null` so HostedBrowserWebview sets no preload
// attribute. One configuration per (environment, profile) for the app session: GOAT 2 has one partition this slice, so
// v1's revalidation has nothing to pick up. The error classes keep v1's names and messages (:16-38). A failed load stays
// null (v1: AsyncResult failure -> Option.getOrNull = null) and is retried on the next mount.
// docs/PROVENANCE.md bridge table.
import type { DesktopPreviewWebviewConfig, EnvironmentId } from "@goat2/contracts";
import { useState, useSyncExternalStore } from "react";

import { previewBridge } from "../components/preview/previewBridge";

export class PreviewWebviewBridgeUnavailableError extends Error {
  readonly environmentId: string;
  override readonly name = "PreviewWebviewBridgeUnavailableError";
  constructor(environmentId: string) {
    super(`Desktop preview configuration is unavailable for environment "${environmentId}".`);
    this.environmentId = environmentId;
  }
}

export class PreviewWebviewConfigLoadError extends Error {
  readonly environmentId: string;
  override readonly cause: unknown;
  override readonly name = "PreviewWebviewConfigLoadError";
  constructor(environmentId: string, cause: unknown) {
    super(`Failed to load desktop preview configuration for environment "${environmentId}".`);
    this.environmentId = environmentId;
    this.cause = cause;
  }
}

// Keep profile last so delimiter-containing ids round-trip (v1 :63-66). An incognito tab passes its own id as the tab
// nonce, so every incognito tab gets its own in-memory partition (two incognito tabs share no cookie or storage).
const CONFIG_KEY_DELIMITER = "\u0000";
const configKey = (environmentId: EnvironmentId, profileId: string | undefined, tabNonce?: string): string =>
  `${environmentId}${CONFIG_KEY_DELIMITER}${tabNonce ?? ""}${CONFIG_KEY_DELIMITER}${profileId ?? ""}`;
// Per-tab configurations are kept for the most recent tabs only, so closed incognito tabs do not accumulate.
const MAX_TAB_CONFIGS = 64;
const tabKeys: string[] = [];
const rememberTabKey = (key: string): void => {
  tabKeys.push(key);
  while (tabKeys.length > MAX_TAB_CONFIGS) {
    const oldest = tabKeys.shift();
    if (oldest !== undefined) loaded.delete(oldest);
  }
};

const loaded = new Map<string, DesktopPreviewWebviewConfig>();
const pending = new Map<string, Promise<DesktopPreviewWebviewConfig>>();

export function loadPreviewWebviewConfig(
  environmentId: EnvironmentId,
  profileId?: string,
  tabNonce?: string,
): Promise<DesktopPreviewWebviewConfig> {
  const key = configKey(environmentId, profileId, tabNonce);
  const done = loaded.get(key);
  if (done) return Promise.resolve(done);
  const bridge = previewBridge;
  if (bridge === null) return Promise.reject(new PreviewWebviewBridgeUnavailableError(environmentId));
  let request = pending.get(key);
  if (!request) {
    request = bridge.getPreviewConfig(environmentId, profileId, ...(tabNonce !== undefined ? [{ tabNonce }] : [])).then(
      (config) => {
        const value: DesktopPreviewWebviewConfig = {
          partition: config.partition,
          webPreferences: config.webPreferences,
          preloadUrl: config.preloadUrl ?? null,
        };
        loaded.set(key, value);
        if (tabNonce !== undefined) rememberTabKey(key);
        pending.delete(key);
        return value;
      },
      (cause: unknown) => {
        pending.delete(key);
        throw new PreviewWebviewConfigLoadError(environmentId, cause);
      },
    );
    pending.set(key, request);
  }
  return request;
}

/** One webview's configuration, loaded once something shows it. It keeps the one it has, also past MAX_TAB_CONFIGS. */
function configSource(key: string, environmentId: EnvironmentId, profileId: string | undefined, tabNonce: string | undefined) {
  let config = loaded.get(key) ?? null;
  return {
    key,
    read: () => config,
    subscribe: (changed: () => void) => {
      if (config !== null) return () => {};
      let live = true;
      loadPreviewWebviewConfig(environmentId, profileId, tabNonce).then(
        (next) => {
          if (!live) return;
          config = next;
          changed();
        },
        (error: unknown) => console.error(error),
      );
      return () => {
        live = false;
      };
    },
  };
}

export function usePreviewWebviewConfig(
  environmentId: EnvironmentId,
  profileId?: string,
  tabNonce?: string,
): DesktopPreviewWebviewConfig | null {
  const key = configKey(environmentId, profileId, tabNonce);
  const [kept, setKept] = useState(() => configSource(key, environmentId, profileId, tabNonce));
  let source = kept;
  if (source.key !== key) {
    source = configSource(key, environmentId, profileId, tabNonce);
    setKept(source);
  }
  return useSyncExternalStore(source.subscribe, source.read, source.read);
}
