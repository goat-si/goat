// M6 Hosted Browser Workspace runtime profile, #fragment pairing-secret hygiene,
// 5-step Host-First fallback state machine, and deterministic preview store (#363, #364).
import type { useWebT } from "../i18n/index.ts";
import { type SnapshotSource, useSelectedSnapshot } from "../lib/selectedSnapshot.ts";

export type RuntimeSurfaceProfile = "desktop-electron" | "web-desktop" | "web-mobile-lite";
export type HostedConnectionPath = "local" | "lan" | "tailnet" | "relay_e2ee" | "reconnecting" | "offline";
export type HostedSessionGate = "ready" | "connecting" | "all_offline" | "tier_gated" | "session_revoked";
export type HostedFakeScene =
  | "hosted-workspace"
  | "hosted-all-offline"
  | "hosted-mobile-handoff"
  | "hosted-mobile-lite"
  | "hosted-qr"
  | "hosted-temp-session";

export interface HostedHostEntry {
  readonly nodeId: string;
  readonly name: string;
  readonly role: "home" | "child" | "cloud";
  readonly os: string;
  readonly online: boolean;
  readonly lastSeenLabel: string;
  readonly runningThreads: number;
  readonly pendingApprovals: number;
  readonly paused?: boolean;
}

export interface HostedLiteThread {
  readonly threadId: string;
  readonly title: string;
  readonly hostName: string;
  readonly preview: string;
  readonly updatedLabel: string;
  readonly status: "running" | "needs_you" | "idle";
}

export interface HostedLiteApproval {
  readonly approvalId: string;
  readonly threadTitle: string;
  readonly hostName: string;
  readonly toolName: string;
  readonly summary: string;
  readonly decision?: "allowed" | "denied";
}

export interface HostedPairingFragment {
  readonly nodeId: string;
  readonly secret: string;
  readonly relayUrl: string | null;
}

export interface HostedWorkspaceSnapshot {
  readonly active: boolean;
  readonly gate: HostedSessionGate;
  readonly path: HostedConnectionPath;
  readonly relayHost: string;
  readonly activeNodeId: string | null;
  readonly hosts: ReadonlyArray<HostedHostEntry>;
  readonly mobileView: "handoff" | "lite";
  readonly liteThreads: ReadonlyArray<HostedLiteThread>;
  readonly liteApprovals: ReadonlyArray<HostedLiteApproval>;
  readonly retrying: boolean;
  readonly fakeScene: HostedFakeScene | null;
}

const HOSTED_SCENES = new Set<string>([
  "hosted-workspace",
  "hosted-all-offline",
  "hosted-mobile-handoff",
  "hosted-mobile-lite",
  "hosted-qr",
  "hosted-temp-session",
]);

export function isHostedFakeScene(scene: string | null): scene is HostedFakeScene {
  return scene !== null && HOSTED_SCENES.has(scene);
}

/** Detect declarative surface profile per §6.9 (desktop-electron | web-desktop | web-mobile-lite). */
export function resolveRuntimeSurfaceProfile(opts?: {
  readonly isDesktopElectron?: boolean;
  readonly viewportWidth?: number;
}): RuntimeSurfaceProfile {
  const isDesktop =
    opts?.isDesktopElectron ?? (typeof window !== "undefined" && Boolean((window as { goat2Desktop?: unknown }).goat2Desktop));
  if (isDesktop) return "desktop-electron";
  const width = opts?.viewportWidth ?? (typeof window !== "undefined" ? window.innerWidth : 1440);
  return width < 768 ? "web-mobile-lite" : "web-desktop";
}

export const HOSTED_NODE_ID_RE = /^[a-z2-7]{26}$/;
const PINNED_SSLIP_RELAY_HOST = "158-180-76-7.sslip.io";
const TRUSTED_TRYGOAT_SUBDOMAIN_RE =
  /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*\.trygoat\.ai$/;

function isLoopbackHost(hostname: string): boolean {
  const lower = hostname.toLowerCase();
  return lower === "127.0.0.1" || lower === "localhost" || lower === "::1" || lower === "[::1]";
}

/** True when built with VITE_GOAT2_HOSTED=1 or served on nightly.app.trygoat.ai / app.trygoat.ai. */
export function isHostedBrowserOrigin(
  loc: Partial<Pick<Location, "hostname">> | undefined = typeof window !== "undefined" ? window.location : undefined,
): boolean {
  if (import.meta.env.VITE_GOAT2_HOSTED === "1") return true;
  if (!loc || typeof loc.hostname !== "string") return false;
  const host = loc.hostname.toLowerCase();
  return host === "app.trygoat.ai" || host === "nightly.app.trygoat.ai";
}

/**
 * Validates a relay origin supplied via #fragment pairing URL.
 * Allows HTTPS official `*.trygoat.ai` and pinned `158-180-76-7.sslip.io`, or loopback `http:` only on non-hosted dev.
 */
export function validateHostedRelayOrigin(
  raw: string,
  opts?: { readonly hostedOrigin?: boolean },
): string | null {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    return null;
  }
  if (url.username || url.password) return null;
  if ((url.pathname !== "" && url.pathname !== "/") || url.search !== "" || url.hash !== "") {
    return null;
  }
  const hostname = url.hostname.toLowerCase();
  const hostedOrigin = opts?.hostedOrigin ?? isHostedBrowserOrigin();
  if (url.protocol === "https:") {
    if (url.port !== "") return null;
    const isTrustedTrygoat = TRUSTED_TRYGOAT_SUBDOMAIN_RE.test(hostname);
    const isPinnedRelay = hostname === PINNED_SSLIP_RELAY_HOST;
    return isTrustedTrygoat || isPinnedRelay ? url.origin : null;
  }
  if (url.protocol === "http:") {
    return !hostedOrigin && isLoopbackHost(hostname) ? url.origin : null;
  }
  return null;
}

let pendingPairingFragment: HostedPairingFragment | null = null;

/**
 * Extracts pairing credentials strictly from URL #fragment (never query string), stashes them in
 * memory-only module state (never localStorage/sessionStorage), and immediately scrubs the fragment
 * from window.history via replaceState so secrets never leak to referrer/logs (#363).
 */
export function extractAndStripPairingFragment(
  loc: (Pick<Location, "hash" | "pathname" | "search"> & Partial<Pick<Location, "hostname">>) | undefined =
    typeof window !== "undefined" ? window.location : undefined,
  hist: Pick<History, "replaceState"> | undefined = typeof window !== "undefined" ? window.history : undefined,
): HostedPairingFragment | null {
  if (!loc || !loc.hash || loc.hash.length <= 1) return null;
  // Read the fragment once, before replaceState: `window.location` is live and reports an empty hash afterwards.
  const raw = loc.hash.startsWith("#") ? loc.hash.slice(1) : loc.hash;
  const params = new URLSearchParams(raw);
  // Leave `#web_auth=` OAuth return fragments for `hostedAuth.extractAndScrubWebAuthFragment()`.
  if (params.has("web_auth")) return null;
  // Always scrub #fragment first so secrets never remain in URL/history even on invalid fragments.
  try {
    hist?.replaceState(null, "", `${loc.pathname}${loc.search}`);
  } catch {
    // Ignore history API errors in restricted sandboxed origins.
  }
  const nodeId = params.get("node")?.trim() ?? "";
  const secret = params.get("pair")?.trim() ?? "";
  const rawRelay = params.get("relay")?.trim() ?? "";
  if (!HOSTED_NODE_ID_RE.test(nodeId) || !secret || /[\s\r\n]/.test(secret)) {
    return null;
  }
  const hostedOrigin =
    loc.hostname !== undefined ? isHostedBrowserOrigin({ hostname: loc.hostname }) : isHostedBrowserOrigin();
  let relayUrl: string | null = null;
  if (rawRelay !== "") {
    relayUrl = validateHostedRelayOrigin(rawRelay, { hostedOrigin });
    if (!relayUrl) return null;
  }
  const parsed: HostedPairingFragment = { nodeId, secret, relayUrl };
  pendingPairingFragment = parsed;
  return parsed;
}

/** One-shot consumer for the stashed in-memory #fragment pairing credentials. */
export function consumePendingPairingFragment(): HostedPairingFragment | null {
  const current = pendingPairingFragment;
  pendingPairingFragment = null;
  return current;
}

/** Build deep-link Universal Link for Step 1 native app handoff (routing only, never embeds tokens). */
export function buildNativeAppDeepLink(nodeId: string | null, threadId?: string | null): string {
  const base = "goat2://open";
  const params = new URLSearchParams();
  if (nodeId) params.set("node", nodeId);
  if (threadId) params.set("thread", threadId);
  const query = params.toString();
  return query ? `${base}?${query}` : base;
}

/** A host's or thread's time label as shown: the two words this store writes itself follow the interface language. */
export function hostedTimeText(label: string, t: ReturnType<typeof useWebT>): string {
  return label === "Now" ? t("botHome.nowLabel") : label === "Offline" ? t("hosted.pathOffline") : label;
}

export function sortHostsOnlineFirst(hosts: ReadonlyArray<HostedHostEntry>): ReadonlyArray<HostedHostEntry> {
  return [...hosts].sort((a, b) => {
    if (a.online !== b.online) return a.online ? -1 : 1;
    if (a.role === "home" && b.role !== "home") return -1;
    if (b.role === "home" && a.role !== "home") return 1;
    return a.name.localeCompare(b.name);
  });
}

export function buildFakeHostedSnapshot(scene: HostedFakeScene): HostedWorkspaceSnapshot {
  const baseThreads: ReadonlyArray<HostedLiteThread> = [
    {
      threadId: "thr-m6-deploy",
      title: "Nightly release rollout check",
      hostName: "mac-studio",
      preview: "22/22 fleet nodes online on goat2-v0.1.0-nightly.20261206.1.",
      updatedLabel: "2m ago",
      status: "needs_you",
    },
    {
      threadId: "thr-m6-ci",
      title: "CI speed optimization audit",
      hostName: "lidge",
      preview: "Windows NSIS packaging dropped from 8.8m to 45s on nightly.",
      updatedLabel: "9m ago",
      status: "running",
    },
  ];
  const baseApprovals: ReadonlyArray<HostedLiteApproval> = [
    {
      approvalId: "apr-01",
      threadTitle: "Nightly release rollout check",
      hostName: "mac-studio",
      toolName: "fleet.restart_host",
      summary: "Reload goat2-host service on cc-04 after staging the signed binary.",
    },
    {
      approvalId: "apr-02",
      threadTitle: "CI speed optimization audit",
      hostName: "lidge",
      toolName: "shell.run",
      summary: "Run cargo test -p goat2-host-ws --lib on branch goat2.",
    },
  ];

  if (scene === "hosted-all-offline") {
    return {
      active: true,
      gate: "all_offline",
      path: "offline",
      relayHost: "relay.trygoat.ai",
      activeNodeId: "node-mbp-hub",
      hosts: [
        {
          nodeId: "node-mbp-hub",
          name: "mbp-hub",
          role: "home",
          os: "macOS arm64",
          online: false,
          lastSeenLabel: "14m ago",
          runningThreads: 0,
          pendingApprovals: 0,
        },
        {
          nodeId: "node-mac-studio",
          name: "mac-studio",
          role: "child",
          os: "macOS arm64",
          online: false,
          lastSeenLabel: "1h ago",
          runningThreads: 0,
          pendingApprovals: 0,
        },
        {
          nodeId: "node-lidge",
          name: "lidge",
          role: "child",
          os: "Linux x64",
          online: false,
          lastSeenLabel: "3h ago",
          runningThreads: 0,
          pendingApprovals: 0,
        },
      ],
      mobileView: "handoff",
      liteThreads: [],
      liteApprovals: [],
      retrying: false,
      fakeScene: scene,
    };
  }

  const mixedHosts: ReadonlyArray<HostedHostEntry> = [
    {
      nodeId: "node-mbp-hub",
      name: "mbp-hub",
      role: "home",
      os: "macOS arm64",
      online: false,
      lastSeenLabel: "12m ago",
      runningThreads: 0,
      pendingApprovals: 0,
    },
    {
      nodeId: "node-mac-studio",
      name: "mac-studio",
      role: "child",
      os: "macOS arm64",
      online: true,
      lastSeenLabel: "Now",
      runningThreads: 3,
      pendingApprovals: 1,
    },
    {
      nodeId: "node-lidge",
      name: "lidge",
      role: "child",
      os: "Linux x64",
      online: true,
      lastSeenLabel: "Now",
      runningThreads: 2,
      pendingApprovals: 1,
    },
  ];

  return {
    active: true,
    gate: "ready",
    path: "relay_e2ee",
    relayHost: "relay.trygoat.ai",
    activeNodeId: scene === "hosted-workspace" ? "node-mbp-hub" : "node-mac-studio",
    hosts: mixedHosts,
    mobileView: scene === "hosted-mobile-lite" ? "lite" : "handoff",
    liteThreads: baseThreads,
    liteApprovals: baseApprovals,
    retrying: false,
    fakeScene: scene,
  };
}

// ---------- Reactive External Store (zero component useEffects) ----------

const INITIAL_HOSTED_STATE: HostedWorkspaceSnapshot = {
  active: false,
  gate: "ready",
  path: "local",
  relayHost: "relay.trygoat.ai",
  activeNodeId: null,
  hosts: [],
  mobileView: "handoff",
  liteThreads: [],
  liteApprovals: [],
  retrying: false,
  fakeScene: null,
};

let hostedState: HostedWorkspaceSnapshot = INITIAL_HOSTED_STATE;
const hostedListeners = new Set<() => void>();
let liveSelectNodeHandler: ((nodeId: string) => void) | null = null;
let liveRetryHandler: (() => void) | null = null;

function emitHosted(next: HostedWorkspaceSnapshot): void {
  hostedState = next;
  for (const listener of hostedListeners) listener();
}

export function registerHostedLiveHandlers(handlers: {
  readonly onSelectNode?: ((nodeId: string) => void) | null;
  readonly onRetry?: (() => void) | null;
}): void {
  if (handlers.onSelectNode !== undefined) liveSelectNodeHandler = handlers.onSelectNode;
  if (handlers.onRetry !== undefined) liveRetryHandler = handlers.onRetry;
}

export function syncHostedLiveWorkspace(patch: Partial<HostedWorkspaceSnapshot>): void {
  if (hostedState.fakeScene !== null) return;
  emitHosted({ ...hostedState, ...patch });
}

export function resetHostedLiveWorkspace(): void {
  if (hostedState.fakeScene !== null) return;
  emitHosted(INITIAL_HOSTED_STATE);
}

export function configureHostedFakeScene(scene: HostedFakeScene | null): void {
  if (scene === null) {
    if (hostedState.fakeScene !== null) emitHosted(INITIAL_HOSTED_STATE);
    return;
  }
  if (hostedState.fakeScene === scene) return;
  emitHosted(buildFakeHostedSnapshot(scene));
}

export function markHostedHostStatus(
  nodeId: string,
  online: boolean,
  lastSeenLabel: string = online ? "Now" : "Offline",
): HostedWorkspaceSnapshot {
  if (hostedState.fakeScene !== null) return hostedState;
  const hasHost = hostedState.hosts.some((h) => h.nodeId === nodeId);
  if (!hasHost) return hostedState;
  const nextHosts = hostedState.hosts.map((h) =>
    h.nodeId === nodeId ? { ...h, online, lastSeenLabel } : h,
  );
  const anyOnline = nextHosts.some((h) => h.online);
  let nextGate = hostedState.gate;
  let nextPath = hostedState.path;
  if (hostedState.gate !== "tier_gated" && hostedState.gate !== "session_revoked") {
    if (!anyOnline) {
      nextGate = "all_offline";
      nextPath = "offline";
    } else if (nodeId === hostedState.activeNodeId) {
      nextGate = "ready";
      nextPath = online ? "relay_e2ee" : "offline";
    }
  }
  emitHosted({
    ...hostedState,
    hosts: nextHosts,
    gate: nextGate,
    path: nextPath,
  });
  return hostedState;
}

export function resetHostedHostsForRetry(): void {
  if (hostedState.fakeScene !== null) return;
  if (hostedState.gate === "tier_gated" || hostedState.gate === "session_revoked") return;
  const nextHosts = hostedState.hosts.map((h) => ({ ...h, online: true, lastSeenLabel: "Now" }));
  emitHosted({
    ...hostedState,
    hosts: nextHosts,
    gate: nextHosts.length === 0 ? "all_offline" : "ready",
    path: nextHosts.length === 0 ? "offline" : "reconnecting",
  });
}

export function selectHostedNode(nodeId: string): void {
  const target = hostedState.hosts.find((h) => h.nodeId === nodeId);
  if (!target) return;
  if (hostedState.fakeScene === null) {
    // Live mode: always transition through "reconnecting" until the new host's Pen WebSocket opens.
    emitHosted({
      ...hostedState,
      activeNodeId: nodeId,
      path: "reconnecting",
      gate: hostedState.gate === "tier_gated" || hostedState.gate === "session_revoked" ? hostedState.gate : "ready",
    });
    liveSelectNodeHandler?.(nodeId);
    return;
  }
  emitHosted({
    ...hostedState,
    activeNodeId: nodeId,
    path: target.online ? (hostedState.path === "offline" ? "relay_e2ee" : hostedState.path) : "offline",
    gate: target.online ? "ready" : hostedState.hosts.some((h) => h.online) ? "ready" : "all_offline",
  });
}

export function retryHostedConnection(): void {
  emitHosted({ ...hostedState, retrying: true });
  if (hostedState.fakeScene === null && liveRetryHandler !== null) {
    liveRetryHandler();
  }
  setTimeout(() => {
    emitHosted({ ...hostedState, retrying: false });
  }, 250);
}

export function enterMobileLiteMode(): void {
  emitHosted({ ...hostedState, mobileView: "lite" });
}

export function decideHostedLiteApproval(approvalId: string, decision: "allowed" | "denied"): void {
  emitHosted({
    ...hostedState,
    liteApprovals: hostedState.liteApprovals.map((item) =>
      item.approvalId === approvalId ? { ...item, decision } : item,
    ),
  });
}

export function sendHostedLiteQuickReply(threadId: string, text: string): void {
  const trimmed = text.trim();
  if (!trimmed) return;
  emitHosted({
    ...hostedState,
    liteThreads: hostedState.liteThreads.map((t) =>
      t.threadId === threadId ? { ...t, preview: trimmed, updatedLabel: "Now", status: "running" } : t,
    ),
  });
}

export function toggleHostedFleetPause(nodeId: string): void {
  emitHosted({
    ...hostedState,
    hosts: hostedState.hosts.map((h) => (h.nodeId === nodeId ? { ...h, paused: !h.paused } : h)),
  });
}

function subscribeHosted(listener: () => void): () => void {
  hostedListeners.add(listener);
  return () => {
    hostedListeners.delete(listener);
  };
}

export function getHostedWorkspaceSnapshot(): HostedWorkspaceSnapshot {
  return hostedState;
}

const HOSTED_WORKSPACE_STORE: SnapshotSource<HostedWorkspaceSnapshot> = { subscribe: subscribeHosted, getSnapshot: getHostedWorkspaceSnapshot };

/** The part of the hosted workspace snapshot a component reads (lib/selectedSnapshot.ts). */
export function useHostedWorkspaceStore<T>(selector: (snapshot: HostedWorkspaceSnapshot) => T): T {
  return useSelectedSnapshot(HOSTED_WORKSPACE_STORE, selector);
}

export function __resetHostedWorkspaceStoreForTests(snapshot?: HostedWorkspaceSnapshot): void {
  pendingPairingFragment = null;
  liveSelectNodeHandler = null;
  liveRetryHandler = null;
  emitHosted(snapshot ?? INITIAL_HOSTED_STATE);
}
