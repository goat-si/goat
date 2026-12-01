import { useSyncExternalStore } from "react";

export type DemoTabName = "bots" | "threads" | "inbox" | "library";

export interface DemoNowCard {
  readonly id: string;
  readonly kind: "needs_you" | "working";
  readonly botName: string;
  readonly botShape: "goat" | "bean" | "hex" | "squircle" | "cloud" | "shield";
  readonly botColor: string;
  readonly title: string;
  readonly subtitle: string;
  readonly actionLabel?: string;
}

export interface DemoBotItem {
  readonly id: string;
  readonly name: string;
  readonly subtitle: string;
  readonly shape: "goat" | "bean" | "hex" | "squircle" | "cloud" | "shield";
  readonly color: string;
  readonly pinned?: boolean;
  readonly needsYou?: boolean;
  readonly favorite?: boolean;
  readonly timeLabel?: string;
}

export interface DemoInboxItem {
  readonly id: string;
  readonly kind: "approval" | "question" | "signin";
  readonly botName: string;
  readonly botShape: "goat" | "bean" | "hex" | "squircle" | "cloud" | "shield";
  readonly botColor: string;
  readonly machineName: string;
  readonly ageLabel: string;
  readonly title: string;
  readonly detail: string;
  readonly options?: ReadonlyArray<{ readonly label: string; readonly recommended?: boolean }>;
  readonly offline?: boolean;
}

export interface DemoThreadItem {
  readonly id: string;
  readonly bucket: "priority" | "working" | "settled";
  readonly projectInitial: string;
  readonly title: string;
  readonly branch: string;
  readonly via?: string;
  readonly prNumber?: number;
  readonly machineName: string;
  readonly statusKind: "input" | "approval" | "done" | "working";
  readonly statusLabel?: string;
  readonly workingMinutes?: number;
}

export interface DemoPreviewState {
  readonly enabled: boolean;
  readonly empty: boolean;
  readonly accountMenuOpen: boolean;
  readonly librarySegment: "files" | "memory";
  readonly nowCards: ReadonlyArray<DemoNowCard>;
  readonly bots: ReadonlyArray<DemoBotItem>;
  readonly inbox: ReadonlyArray<DemoInboxItem>;
  readonly threads: ReadonlyArray<DemoThreadItem>;
  readonly openPrCount: number;
  readonly machineCount: number;
  readonly onlineMachineCount: number;
  readonly accountName: string;
  readonly accountEmail: string;
}

const INACTIVE_DEMO_STATE: DemoPreviewState = {
  enabled: false,
  empty: false,
  accountMenuOpen: false,
  librarySegment: "memory",
  nowCards: [],
  bots: [],
  inbox: [],
  threads: [],
  openPrCount: 0,
  machineCount: 0,
  onlineMachineCount: 0,
  accountName: "",
  accountEmail: "",
};

const POPULATED_DEMO_STATE: DemoPreviewState = {
  enabled: true,
  empty: false,
  accountMenuOpen: false,
  librarySegment: "memory",
  openPrCount: 3,
  machineCount: 4,
  onlineMachineCount: 3,
  accountName: "Jun Kim",
  accountEmail: "jun@lidgeai.com",
  nowCards: [
    {
      id: "now-1",
      kind: "needs_you",
      botName: "Reviewer",
      botShape: "squircle",
      botColor: "#E9782F",
      title: "Merge PR #7712?",
      subtitle: "MacBook Pro",
      actionLabel: "Answer",
    },
    {
      id: "now-2",
      kind: "working",
      botName: "GOAT",
      botShape: "goat",
      botColor: "#2E2E30",
      title: "Fix card order",
      subtitle: "Working 3m · Mac Studio",
    },
    {
      id: "now-3",
      kind: "working",
      botName: "CI Watch",
      botShape: "bean",
      botColor: "#B4644A",
      title: "Rerun Windows gate",
      subtitle: "Working 12m · cc-02",
    },
  ],
  bots: [
    {
      id: "main",
      name: "GOAT",
      subtitle: "Coordinating 2 lanes on Mac Studio",
      shape: "goat",
      color: "#2E2E30",
      pinned: true,
      needsYou: true,
      favorite: true,
    },
    {
      id: "ci-watch",
      name: "CI Watch",
      subtitle: "Watching goat2 nightly checks",
      shape: "bean",
      color: "#B4644A",
      pinned: true,
    },
    {
      id: "release-notes",
      name: "Release Notes",
      subtitle: "Drafting v2.1 changelog",
      shape: "hex",
      color: "#1C4FD9",
      pinned: true,
    },
    {
      id: "reviewer",
      name: "Reviewer",
      subtitle: "Your call on #7712",
      shape: "squircle",
      color: "#E9782F",
      needsYou: true,
    },
    {
      id: "browser-hand",
      name: "Browser Hand",
      subtitle: "Needs a Luma sign-in code",
      shape: "cloud",
      color: "#5C9A57",
      needsYou: true,
    },
    {
      id: "standup",
      name: "Standup",
      subtitle: "Next 7:00 AM",
      shape: "shield",
      color: "#5F6672",
      timeLabel: "Yesterday",
    },
  ],
  inbox: [
    {
      id: "inbox-approval-1",
      kind: "approval",
      botName: "GOAT",
      botShape: "goat",
      botColor: "#2E2E30",
      machineName: "Mac Studio",
      ageLabel: "2m",
      title: "Run git push origin goat2?",
      detail: "fix-card-order · goat2 · Codex",
    },
    {
      id: "inbox-question-1",
      kind: "question",
      botName: "Reviewer",
      botShape: "squircle",
      botColor: "#E9782F",
      machineName: "MacBook Pro",
      ageLabel: "9m",
      title: "Which database for the cache?",
      detail: "mobile-sqlite · goat2",
      options: [
        { label: "SQLite (WAL)", recommended: true },
        { label: "In-memory LRU" },
        { label: "Postgres" },
      ],
    },
    {
      id: "inbox-signin-1",
      kind: "signin",
      botName: "GOAT",
      botShape: "goat",
      botColor: "#2E2E30",
      machineName: "juns-MacBook-Pro",
      ageLabel: "14m",
      title: "github.com needs a sign-in code",
      detail:
        "Enter the 6-digit code from your authenticator. It goes only to that Mac and is not stored on this phone.",
    },
  ],
  threads: [
    {
      id: "t-1",
      bucket: "priority",
      projectInitial: "G",
      title: "Fix empty list fallback",
      branch: "goat",
      via: "Reviewer",
      prNumber: 7712,
      machineName: "MacBook Pro",
      statusKind: "input",
      statusLabel: "Input",
    },
    {
      id: "t-2",
      bucket: "priority",
      projectInitial: "I",
      title: "Deploy ima2 to prod",
      branch: "ima2",
      machineName: "cc-02",
      statusKind: "approval",
      statusLabel: "Approval",
    },
    {
      id: "t-3",
      bucket: "priority",
      projectInitial: "I",
      title: "Perf Lane 9: Windows sqlite",
      branch: "ima2 · test/win",
      machineName: "desktop-c795",
      statusKind: "done",
    },
    {
      id: "t-4",
      bucket: "working",
      projectInitial: "G",
      title: "Perf Lane 6: Shell-snapshot",
      branch: "goat",
      prNumber: 7730,
      machineName: "cc-02",
      statusKind: "working",
      workingMinutes: 3,
    },
    {
      id: "t-5",
      bucket: "working",
      projectInitial: "G",
      title: "Perf Lane 5: Keepalive leak",
      branch: "goat",
      machineName: "Mac Studio",
      statusKind: "working",
      workingMinutes: 12,
    },
  ],
};

let currentDemoState: DemoPreviewState = INACTIVE_DEMO_STATE;
const listeners = new Set<() => void>();

function emitDemoChange() {
  for (const listener of listeners) listener();
}

export function isMobilePreviewDemoAllowed(): boolean {
  return (
    (typeof __DEV__ !== "undefined" && __DEV__) || process.env.EXPO_PUBLIC_SHOWCASE === "1"
  );
}

export function getMobilePreviewDemoState(): DemoPreviewState {
  if (!isMobilePreviewDemoAllowed()) return INACTIVE_DEMO_STATE;
  return currentDemoState;
}

export function useMobilePreviewDemoState(): DemoPreviewState {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getMobilePreviewDemoState,
    getMobilePreviewDemoState,
  );
}

export function setMobilePreviewDemoState(patch: Partial<DemoPreviewState> | null) {
  if (!isMobilePreviewDemoAllowed()) return;
  if (patch === null) {
    currentDemoState = INACTIVE_DEMO_STATE;
    emitDemoChange();
    return;
  }
  const empty = patch.empty ?? false;
  const base =
    currentDemoState.enabled && !currentDemoState.empty ? currentDemoState : POPULATED_DEMO_STATE;
  currentDemoState = empty
    ? {
        ...POPULATED_DEMO_STATE,
        ...patch,
        enabled: true,
        empty: true,
        nowCards: [],
        inbox: [],
        threads: [],
      }
    : {
        ...base,
        ...patch,
        enabled: true,
        empty: false,
      };
  emitDemoChange();
}

export function dismissMobileDemoInboxItem(id: string) {
  if (!isMobilePreviewDemoAllowed() || !currentDemoState.enabled) return;
  currentDemoState = {
    ...currentDemoState,
    inbox: currentDemoState.inbox.filter((item) => item.id !== id),
    nowCards: currentDemoState.nowCards.filter((card) =>
      id === "inbox-question-1" ? card.id !== "now-1" : true,
    ),
  };
  emitDemoChange();
}

export function parseDemoSceneSpec(raw: string): {
  readonly tab?: DemoTabName;
  readonly empty?: boolean;
  readonly accountMenuOpen?: boolean;
  readonly librarySegment?: "files" | "memory";
  readonly reset?: boolean;
} | null {
  if (!isMobilePreviewDemoAllowed()) return null;
  const trimmed = raw.trim().toLowerCase();
  if (!trimmed.startsWith("demo:")) return null;
  const parts = trimmed.slice("demo:".length).split(":").filter(Boolean);
  if (parts.includes("reset")) return { reset: true };
  const first = parts[0];
  const tab: DemoTabName | undefined =
    first === "bots" || first === "threads" || first === "inbox" || first === "library"
      ? first
      : undefined;
  const empty = parts.includes("empty");
  const accountMenuOpen = parts.includes("menu");
  const librarySegment = parts.includes("files")
    ? "files"
    : parts.includes("memory")
      ? "memory"
      : undefined;
  return { tab, empty, accountMenuOpen, librarySegment };
}

export function parseDemoDeepLink(url: string): {
  readonly tab?: DemoTabName;
  readonly empty?: boolean;
  readonly accountMenuOpen?: boolean;
  readonly librarySegment?: "files" | "memory";
  readonly reset?: boolean;
} | null {
  if (!isMobilePreviewDemoAllowed()) return null;
  try {
    const parsed = new URL(url);
    const host = parsed.hostname.toLowerCase();
    const path = parsed.pathname.replace(/^\/+/, "").toLowerCase();
    if (host !== "demo" && !path.startsWith("demo")) return null;
    if (parsed.searchParams.get("reset") === "1") {
      return { reset: true };
    }
    const rawTab = parsed.searchParams.get("tab") ?? path.replace(/^demo\/?/, "");
    const tab: DemoTabName | undefined =
      rawTab === "bots" || rawTab === "threads" || rawTab === "inbox" || rawTab === "library"
        ? rawTab
        : undefined;
    const empty = parsed.searchParams.get("empty") === "1";
    const accountMenuOpen = parsed.searchParams.get("menu") === "1";
    const seg = parsed.searchParams.get("segment");
    const librarySegment = seg === "files" || seg === "memory" ? seg : undefined;
    return { tab, empty, accountMenuOpen, librarySegment };
  } catch {
    return null;
  }
}
