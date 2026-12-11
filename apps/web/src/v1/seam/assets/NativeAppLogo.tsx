// Seam (lane CM-5): renders a native desktop application icon from either a pre-minted
// `list_desktop_apps` `iconUrl` or an on-demand `native-app-icon` asset URL, with seamless
// fallback (e.g. MonitorIcon / BrowserIcon) while loading or when unavailable.
import type { AssetResource } from "@goat2/contracts";
import type { NativeAppIconRef } from "@goat2/contracts-rs";
import { useState, type ReactNode } from "react";
import { cn } from "../../lib/utils.ts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment.ts";
import { resolveAssetDisplayUrl } from "../goat2/timeline/assetUrl.ts";
import { useAssetUrlState } from "./assetUrls.ts";

type V1NativeAppRef = Extract<AssetResource, { _tag: "native-app-icon" }>["app"];

const APP_ID_PATTERN = /^[A-Za-z0-9._-]+$/;
const loadedLogoSrcs = new Set<string>();
const MAX_LOADED_LOGO_SRCS = 512;

function rememberLoadedSrc(src: string): void {
  if (loadedLogoSrcs.has(src)) return;
  if (loadedLogoSrcs.size >= MAX_LOADED_LOGO_SRCS) {
    const oldest = loadedLogoSrcs.values().next().value;
    if (oldest !== undefined) loadedLogoSrcs.delete(oldest);
  }
  loadedLogoSrcs.add(src);
}

/** Clears in-memory loaded logo cache (used by tests). */
export function clearLoadedNativeAppLogoCache(): void {
  loadedLogoSrcs.clear();
}

/** Builds the best `NativeAppIconRef` for an app from its bundle path, bundle id, or display name. */
export function buildNativeAppIconRef(input: {
  readonly bundlePath?: string | undefined;
  readonly bundleId?: string | undefined;
  readonly name?: string | undefined;
}): NativeAppIconRef | null {
  const path = input.bundlePath?.trim();
  if (path && path.toLowerCase().endsWith(".app")) {
    return { _tag: "app-path", path };
  }
  const bundleId = input.bundleId?.trim();
  if (bundleId && APP_ID_PATTERN.test(bundleId)) {
    return { _tag: "bundle-id", bundleId };
  }
  const name = input.name?.trim();
  if (name && !name.includes("/") && !name.includes("\\")) {
    return { _tag: "display-name", displayName: name };
  }
  return null;
}

function toV1NativeAppRef(app: NativeAppIconRef): V1NativeAppRef {
  switch (app._tag) {
    case "app-path":
      return { _tag: "app-path", path: app.path };
    case "bundle-id":
      return { _tag: "app-id", appId: app.bundleId };
    case "app-id":
      return { _tag: "app-id", appId: app.appId };
    case "display-name":
      return { _tag: "display-name", displayName: app.displayName };
  }
}

export interface NativeAppLogoProps {
  readonly app: NativeAppIconRef | null;
  readonly iconUrl?: string | undefined;
  readonly className?: string | undefined;
  readonly fallback: ReactNode;
}

function resolveTrustedDirectIconUrl(rawIconUrl: string | undefined): string | null {
  if (!rawIconUrl) return null;
  const trimmed = rawIconUrl.trim();
  if (!trimmed.startsWith("/api/assets/") && !trimmed.startsWith("data:image/png;base64,")) {
    return null;
  }
  return resolveAssetDisplayUrl(trimmed);
}

export function NativeAppLogo(props: NativeAppLogoProps) {
  const [failedSrcs, setFailedSrcs] = useState<ReadonlySet<string>>(() => new Set());
  const [loadedSrc, setLoadedSrc] = useState<string | null>(null);

  const directSrc = resolveTrustedDirectIconUrl(props.iconUrl);
  const directUsable = directSrc !== null && !failedSrcs.has(directSrc);

  const resource: AssetResource | null =
    !directUsable && props.app !== null
      ? { _tag: "native-app-icon", app: toV1NativeAppRef(props.app) }
      : null;

  const minted = useAssetUrlState(GOAT2_ENVIRONMENT_ID, resource);
  const mintedSrc = minted._tag === "Success" && !failedSrcs.has(minted.url) ? minted.url : null;
  const activeSrc = directUsable ? directSrc : mintedSrc;

  if (!activeSrc) {
    return <>{props.fallback}</>;
  }

  const isLoaded = loadedSrc === activeSrc || loadedLogoSrcs.has(activeSrc);
  const handleLoad = () => {
    rememberLoadedSrc(activeSrc);
    setLoadedSrc(activeSrc);
  };
  const handleError = () => {
    loadedLogoSrcs.delete(activeSrc);
    setFailedSrcs((prev) => {
      if (prev.has(activeSrc)) return prev;
      const next = new Set(prev);
      next.add(activeSrc);
      return next;
    });
  };

  if (isLoaded) {
    return (
      <img
        src={activeSrc}
        alt=""
        aria-hidden="true"
        decoding="async"
        draggable={false}
        data-native-app-logo="true"
        className={cn("size-3.5 shrink-0 rounded-[3px] object-contain", props.className)}
        onError={handleError}
      />
    );
  }

  return (
    <>
      {props.fallback}
      <img
        src={activeSrc}
        alt=""
        aria-hidden="true"
        decoding="async"
        className="hidden"
        // Inline, so v1's unlayered `.chat-markdown img` / `.chat-markdown-file-link > img` display rules (index.css)
        // cannot show the preload in a message; the layered `hidden` utility loses to them.
        style={{ display: "none" }}
        data-native-app-logo-preload="true"
        onLoad={handleLoad}
        onError={handleError}
      />
    </>
  );
}
