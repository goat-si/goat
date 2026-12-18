// @vitest-environment jsdom
import type { EnvironmentId } from "@goat2/contracts";
import { searchGoat2Memory } from "../../connection/goat2RuntimeBridge";
import * as Effect from "effect/Effect";
import * as fs from "node:fs";
import * as path from "node:path";
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const { Children } = vi.hoisted(() => ({
  Children: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));
const accessibility = vi.hoisted(() => ({ listener: null as ((enabled: boolean) => void) | null }));
// The bot memory reset (#5215) calls the host through the live transport session, whose module graph loads Expo's
// native runtime; this screen test stubs that boundary.
vi.mock("../../lib/goat2SessionActions", () => ({ confirmResetMobileBotMemory: vi.fn() }));

vi.mock("../../persistence/namespaced-secure-store", () => ({ secureStore: { getItem: async () => null, setItem: async () => {}, removeItem: async () => {} } }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

vi.mock("react-native", () => ({
  AccessibilityInfo: { isScreenReaderEnabled: () => Promise.resolve(false), addEventListener: (_: string, listener: (enabled: boolean) => void) => { accessibility.listener = listener; return { remove: () => { accessibility.listener = null; } }; } },
  View: ({ children, onTouchStart, onTouchEnd }: { children?: ReactNode; onTouchStart?: () => void; onTouchEnd?: () => void }) => <div onTouchStart={onTouchStart} onTouchEnd={onTouchEnd}>{children}</div>,
  Modal: ({ visible, children }: { visible?: boolean; children?: ReactNode }) =>
    visible ? <div data-modal="true">{children}</div> : null,
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
    className,
    disabled,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    className?: string;
    disabled?: boolean;
  }) => (
    <button type="button" aria-label={accessibilityLabel} className={className} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
}));

vi.mock("../../i18n/I18nProvider", () => ({
  useFormattingLocale: () => "en-US",
  useGT: () => (source: string, variables?: Readonly<Record<string, unknown>>) =>
    source.replace(/\{(\w+)\}/g, (_, key: string) => String(variables?.[key] ?? `{${key}}`)),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => null,
}));

vi.mock("../../state/server", () => ({
  serverEnvironment: {
    configValueAtom: () => ({}),
  },
}));

vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({
    isLoadingSavedConnection: false,
    savedConnectionsById: {
      "env-goat2": { environmentLabel: "Home Mac" },
    },
  }),
}));

vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: Children,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  AppTextInput: ({
    value,
    onChangeText,
    placeholder,
    accessibilityLabel,
  }: {
    value?: string;
    onChangeText?: (text: string) => void;
    placeholder?: string;
    accessibilityLabel?: string;
  }) => (
    <input
      aria-label={accessibilityLabel}
      placeholder={placeholder}
      value={value ?? ""}
      onChange={(event) => onChangeText?.(event.target.value)}
    />
  ),
}));

vi.mock("../../components/ui/SegmentedControl", () => ({
  SegmentedControl: <Value extends string>({
    options,
    selected,
    onSelect,
  }: {
    options: readonly { readonly value: Value; readonly label: string }[];
    selected: Value;
    onSelect: (value: Value) => void;
  }) => (
    <div role="tablist">
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          role="tab"
          aria-selected={option.value === selected}
          onClick={() => onSelect(option.value)}
        >
          {option.label}
        </button>
      ))}
    </div>
  ),
}));

// The native menu renders its trigger and, in this test, its actions as menu items.
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Menu", () => ({
  Menu: ({
    actions,
    onPressAction,
    children,
  }: {
    actions: readonly { id?: string; title: string; state?: string }[];
    onPressAction?: (event: { nativeEvent: { event: string } }) => void;
    children?: ReactNode;
  }) => (
    <div>
      {children}
      {actions.map((action) => (
        <button
          key={action.id}
          type="button"
          role="menuitem"
          aria-checked={action.state === "on"}
          onClick={() => onPressAction?.({ nativeEvent: { event: action.id ?? "" } })}
        >
          {action.title}
        </button>
      ))}
    </div>
  ),
}));

vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({
    title,
    footer,
    children,
  }: {
    title?: string;
    footer?: string;
    children?: ReactNode;
  }) => (
    <section>
      {title ? <h2>{title}</h2> : null}
      {children}
      {footer ? <p>{footer}</p> : null}
    </section>
  ),
}));

vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: ({
    label,
    subtitle,
    value,
    onValueChange,
  }: {
    label: string;
    subtitle?: string;
    value: boolean | null;
    onValueChange: (next: boolean) => void;
  }) => (
    <button type="button" onClick={() => onValueChange(!value)}>
      {label}
      {subtitle ? ` ${subtitle}` : ""}
    </button>
  ),
}));

vi.mock("./components/SettingsRow", () => ({
  SettingsRow: ({
    label,
    value,
    onPress,
  }: {
    label: string;
    value?: string;
    onPress?: () => void;
  }) => (
    <button type="button" onClick={onPress}>
      {label}
      {value ? ` ${value}` : ""}
    </button>
  ),
}));

vi.mock("../../components/ui/ListRowLayout", () => ({
  ListRowLayout: ({ label, detail }: { label: string; detail?: string }) => (
    <div>
      {label}
      {detail ? " " + detail : ""}
    </div>
  ),
}));

vi.mock("./components/SettingsActionRow", () => ({
  SettingsActionRow: ({
    label,
    onPress,
    disabled,
  }: {
    label: string;
    onPress: () => void;
    disabled?: boolean;
  }) => (
    <button type="button" disabled={disabled} onClick={onPress}>
      {label}
    </button>
  ),
}));

import {
  FORBIDDEN_MEMORY_JARGON_PATTERN,
  MemoryV2Screen,
  buildDefaultMemoryV2Snapshot,
  formatMemoryBytes,
  formatSemanticStateLabel,
  groupHistoryRunsByDay,
  groupMemoryV2Files,
  parseAccessibleDiffLines,
  type MemoryV2Snapshot,
} from "./MemoryV2Screen";

const TEST_ENV = "env-goat2" as EnvironmentId;

const SAMPLE_SNAPSHOT: MemoryV2Snapshot = {
  deviceLabel: "Home Mac",
  memoryEnabled: true,
  hasGitDir: true,
  syncedDeviceCount: 2,
  totalDeviceCount: 3,
  episodicRetention: "90d",
  dreamEnabled: true,
  dreamRequireL1Approval: true,
  dreamLeaderDevice: "Home Mac",
  isDreamLeader: true,
  dreamLastRunAt: "2026-12-02T04:00:00Z",
  dreamPendingSessions: 7,
  dreamStage: null,
  semantic: {
    enabled: true,
    state: "ready_warm",
    modelLabel: "Bekko a8m · MIT",
    downloadPercent: null,
    indexedSections: 42,
    ramBytes: 89 * 1024 * 1024,
    error: null,
  },
  sync: {
    enabled: true,
    pendingRemovals: 1,
    peers: [
      {
        deviceId: "peer-1",
        name: "Work MacBook",
        connected: true,
        lastSyncAt: "2026-12-02T08:30:00Z",
      },
    ],
  },
  storage: {
    filesBytes: 24 * 1024,
    historyBytes: 128 * 1024,
    searchIndexBytes: 2 * 1024 * 1024,
    syncQueueBytes: 12 * 1024,
    quotaBytes: 64 * 1024 * 1024,
  },
  files: [
    {
      id: "page-user",
      path: "USER.md",
      title: "User Profile",
      group: "core",
      bytes: 1240,
      updatedAt: "2026-12-02T07:00:00Z",
      synced: true,
      currentFacts: ["Prefers Rust and folder-first Markdown storage."],
      historyEntries: ["[2026-11-28] Evaluated hybrid storage options."],
      historyVersionCount: 4,
    },
    {
      id: "page-proj",
      path: "projects/goat2.md",
      title: "GOAT 2",
      group: "projects",
      bytes: 3400,
      updatedAt: "2026-12-02T06:00:00Z",
      synced: true,
      currentFacts: ["Pen 2 memory sync connects trusted devices only."],
      historyEntries: [],
      historyVersionCount: 2,
    },
    {
      id: "page-bot",
      path: "bots/ops-bot/MEMORY.md",
      title: "Ops Bot",
      group: "bots",
      botId: "ops-bot",
      bytes: 820,
      updatedAt: "2026-12-01T15:00:00Z",
      synced: true,
      currentFacts: ["Run canary verification before Seoul deploys."],
      historyEntries: [],
      historyVersionCount: 1,
    },
  ],
  historyRuns: [
    {
      runId: "run-dream-1",
      kind: "dreaming",
      at: "2026-12-02T04:00:00Z",
      deviceLabel: "Home Mac",
      summary: "+3 facts added, 1 moved to History, 0 removed",
      revertible: true,
      files: [
        {
          path: "projects/goat2.md",
          unifiedDiff: [
            "--- a/projects/goat2.md",
            "+++ b/projects/goat2.md",
            "-updated: 2026-12-01T00:00:00Z",
            "+updated: 2026-12-02T04:00:00Z",
            "+Pen 2 memory sync connects trusted devices only.",
            "-Legacy sync placeholder",
          ].join("\n"),
          factsAdded: 3,
          factsMovedToHistory: 1,
          factsRemoved: 0,
        },
      ],
    },
    {
      runId: "run-extract-1",
      kind: "extraction",
      at: "2026-12-01T04:00:00Z",
      deviceLabel: "Home Mac",
      summary: "+4 notes appended to episodic/2026-12-01",
      revertible: true,
      files: [
        {
          path: "episodic/2026-12-01/home-mac.md",
          unifiedDiff: "+Decided on Bekko a8m for local semantic search.",
          factsAdded: 4,
          factsMovedToHistory: 0,
          factsRemoved: 0,
        },
      ],
    },
  ],
  bots: [
    {
      botId: "ops-bot",
      name: "Ops Bot",
      excludeSharedMemory: false,
      botMemoryCharsUsed: 640,
      botMemoryCharsBudget: 2000,
    },
  ],
  effectivePromptSlots: [
    {
      slot: "User Profile",
      path: "USER.md",
      charsUsed: 412,
      charsBudget: 2000,
      truncatedChars: 0,
      included: true,
    },
    {
      slot: "Global Operating Rules",
      path: "MEMORY.md",
      charsUsed: 890,
      charsBudget: 2500,
      truncatedChars: 0,
      included: true,
    },
    {
      slot: "Bot Memory",
      path: "bots/ops-bot/MEMORY.md",
      charsUsed: 640,
      charsBudget: 2000,
      truncatedChars: 0,
      included: true,
    },
    {
      slot: "Filing Taxonomy",
      path: "TAXONOMY.md",
      charsUsed: 0,
      charsBudget: 0,
      truncatedChars: 0,
      included: false,
      reason: "Filing guide only; never injected on normal turns.",
    },
  ],
};

let container: HTMLDivElement | null = null;
let root: ReturnType<typeof createRoot> | null = null;

afterEach(async () => {
  if (root) {
    await act(async () => {
      root?.unmount();
    });
    root = null;
  }
  container?.remove();
  container = null;
});

async function mountScreen(props: Parameters<typeof MemoryV2Screen>[0]) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(<MemoryV2Screen {...props} />);
  });
  return container;
}

function findButton(rootEl: HTMLElement, text: string): HTMLButtonElement | undefined {
  return [...rootEl.querySelectorAll("button")].find((button) =>
    button.textContent?.includes(text),
  );
}

/** Button whose visible label is exactly `text` ("Revert" must not match the "Reverts" filter). */
function findButtonExact(rootEl: HTMLElement, text: string): HTMLButtonElement | undefined {
  return [...rootEl.querySelectorAll("button")].find(
    (button) => button.textContent?.trim() === text,
  );
}

describe("Memory v3 sections", () => {
  it.each([
    [{ state: "ready" as const, sources: [] }, "No external sources yet."],
    [{ state: "error" as const, sources: [] }, "External sources could not be loaded."],
  ])("shows external source list state", async (externalSources, message) => {
    const screen = await mountScreen({ environmentId: "test" as never, snapshot: { ...SAMPLE_SNAPSHOT, externalSources } });
    expect(screen.textContent).toContain(message);
    expect(screen.textContent).toContain("Add or remove folders in Settings > Memory on a desktop.");
  });

  it("filters people by kind and shows external source details", async () => {
    const base = SAMPLE_SNAPSHOT.files[0]!;
    const screen = await mountScreen({ environmentId: "test" as never, snapshot: {
      ...SAMPLE_SNAPSHOT,
      files: [{ ...base, path: "entities/a.md", group: "people", entityKind: "person" }, { ...base, path: "entities/b.md", group: "people", entityKind: "org" }],
      externalSources: { state: "ready", sources: [{ id: "s", label: "Notes", state: "ready", fileCount: 3, lastIndexedAt: "2026-12-12T00:00:00Z" }] },
    } });
    expect(screen.textContent).toContain("Notes");
    expect(screen.textContent).toContain("3 files");
    await act(async () => { findButtonExact(screen, "Person")?.click(); });
    expect(screen.textContent).toContain("entities/a.md");
    expect(screen.textContent).not.toContain("entities/b.md");
  });
});

describe("MemoryV2Screen helpers", () => {
  it("groups files by folder, hides empty groups, and respects scope filtering", () => {
    const allGroups = groupMemoryV2Files(SAMPLE_SNAPSHOT.files, "all");
    expect(allGroups.map((group) => group.group)).toEqual(["core", "projects", "bots"]);

    const sharedGroups = groupMemoryV2Files(SAMPLE_SNAPSHOT.files, "shared");
    expect(sharedGroups.map((group) => group.group)).toEqual(["core", "projects"]);

    const botGroups = groupMemoryV2Files(SAMPLE_SNAPSHOT.files, "bot:ops-bot");
    expect(botGroups.map((group) => group.group)).toEqual(["bots"]);
  });

  it("hides updated timestamp metadata churn by default in accessible diff lines", () => {
    const diff = SAMPLE_SNAPSHOT.historyRuns[0]?.files[0]?.unifiedDiff ?? "";
    const hidden = parseAccessibleDiffLines(diff, false);
    expect(hidden.hiddenMetaCount).toBe(2);
    expect(hidden.lines).toEqual([
      { kind: "add", text: "Pen 2 memory sync connects trusted devices only." },
      { kind: "remove", text: "Legacy sync placeholder" },
    ]);

    const shown = parseAccessibleDiffLines(diff, true);
    expect(shown.hiddenMetaCount).toBe(0);
    expect(shown.lines).toHaveLength(4);
  });

  it("groups history runs by day and filters by kind", () => {
    const allDays = groupHistoryRunsByDay(SAMPLE_SNAPSHOT.historyRuns, "all");
    expect(allDays).toHaveLength(2);

    const dreamingOnly = groupHistoryRunsByDay(SAMPLE_SNAPSHOT.historyRuns, "dreaming");
    expect(dreamingOnly).toHaveLength(1);
    expect(dreamingOnly[0]?.runs[0]?.runId).toBe("run-dream-1");
  });

  it("formats bytes, semantic states, search matches, and default snapshot cleanly", () => {
    expect(formatMemoryBytes(0)).toBe("0 B");
    expect(formatMemoryBytes(1536)).toBe("1.5 KB");
    expect(formatSemanticStateLabel(SAMPLE_SNAPSHOT.semantic)).toContain("Ready (Warm");
    expect(buildDefaultMemoryV2Snapshot("Home Mac", true).effectivePromptSlots).toHaveLength(4);
  });
});

describe("MemoryV2Screen 3-tab rendering and copy guardrails", () => {
  it("does not claim mobile History can restore a removed file", async () => {
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: { onRemoveFile: vi.fn() } });
    await act(async () => { findButtonExact(el, "Remove")?.click(); });
    expect(el.textContent).not.toContain("You can restore it from History.");
  });
  it("waits for confirmation, offers undo with the cached content, and expires after 10 seconds", async () => {
    vi.useFakeTimers();
    try {
      let confirm!: (value: { content: string }) => void;
      const onRemoveFile = vi.fn(() => new Promise<{ content: string }>((resolve) => { confirm = resolve; }));
      const onUndoRemove = vi.fn().mockResolvedValue("restored");
      const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: { onRemoveFile, onUndoRemove } });
      await act(async () => { findButtonExact(el, "Remove")?.click(); });
      await act(async () => { findButtonExact(el, "Confirm remove")?.click(); });
      expect(el.textContent).toContain("Removing…");
      expect(el.textContent).not.toContain("Removed USER.md");
      await act(async () => { confirm({ content: "cached content" }); });
      expect(el.textContent).toContain("Removed USER.md");
      expect(el.textContent).toContain("To restore it later, open GOAT on Home Mac.");
      await act(async () => { findButtonExact(el, "Undo")?.click(); });
      expect(onUndoRemove).toHaveBeenCalledWith("USER.md", "cached content");
      expect(el.textContent).not.toContain("Removed USER.md");
      await act(async () => { findButtonExact(el, "Remove")?.click(); });
      await act(async () => { findButtonExact(el, "Confirm remove")?.click(); });
      await act(async () => { confirm({ content: "second" }); });
      await act(async () => { vi.advanceTimersByTime(9999); });
      expect(el.textContent).toContain("Removed USER.md");
      await act(async () => { vi.advanceTimersByTime(1); });
      expect(el.textContent).not.toContain("Removed USER.md");
    } finally { vi.useRealTimers(); }
  });
  it("keeps retry after an undo error and drops undo on conflict", async () => {
    const onUndoRemove = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce("conflict");
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: {
      onRemoveFile: async () => ({ content: "cached" }), onUndoRemove,
    } });
    await act(async () => { findButtonExact(el, "Remove")?.click(); });
    await act(async () => { findButtonExact(el, "Confirm remove")?.click(); });
    await act(async () => { findButtonExact(el, "Undo")?.click(); });
    expect(findButtonExact(el, "Try again")).toBeDefined();
    await act(async () => { findButtonExact(el, "Try again")?.click(); });
    expect(onUndoRemove).toHaveBeenLastCalledWith("USER.md", "cached");
    expect(el.textContent).toContain("A file with that name exists again; nothing was overwritten.");
    expect(findButtonExact(el, "Undo")).toBeUndefined();
    expect(findButton(el, "USER.md")).toBeDefined();
  });
  it("pauses expiry while offline, touched, or a screen reader is active", async () => {
    vi.useFakeTimers();
    try {
      const actions = { onRemoveFile: async () => ({ content: "cached" }), onUndoRemove: async () => "restored" as const };
      const props = { environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions };
      const el = await mountScreen(props);
      await act(async () => { findButtonExact(el, "Remove")?.click(); });
      await act(async () => { findButtonExact(el, "Confirm remove")?.click(); });
      await act(async () => { vi.advanceTimersByTime(2000); root?.render(<MemoryV2Screen {...props} online={false} />); });
      await act(async () => { vi.advanceTimersByTime(20000); });
      expect(el.textContent).toContain("Removed USER.md");
      expect(el.textContent).not.toContain("Reconnect this environment to manage its memory.");
      expect(findButtonExact(el, "Undo")?.disabled).toBe(false);
      await act(async () => { root?.render(<MemoryV2Screen {...props} online />); });
      const toast = findButtonExact(el, "Undo")!.parentElement!.parentElement!;
      await act(async () => { toast.dispatchEvent(new Event("touchstart", { bubbles: true })); });
      await act(async () => { vi.advanceTimersByTime(20000); });
      expect(el.textContent).toContain("Removed USER.md");
      await act(async () => { accessibility.listener?.(true); toast.dispatchEvent(new Event("touchend", { bubbles: true })); });
      await act(async () => { vi.advanceTimersByTime(20000); });
      expect(el.textContent).toContain("Removed USER.md");
      await act(async () => { accessibility.listener?.(false); });
      await act(async () => { vi.advanceTimersByTime(8000); });
      expect(el.textContent).not.toContain("Removed USER.md");
    } finally { vi.useRealTimers(); }
  });
  it("shows a retryable error when removal fails", async () => {
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: {
      onRemoveFile: async () => { throw new Error("read failed"); }, onUndoRemove: async () => "restored",
    } });
    await act(async () => { findButtonExact(el, "Remove")?.click(); });
    await act(async () => { findButtonExact(el, "Confirm remove")?.click(); });
    expect(el.textContent).toContain("Could not remove this file. Please try again.");
    expect(findButtonExact(el, "Confirm remove")).toBeDefined();
    expect(findButtonExact(el, "Undo")).toBeUndefined();
  });
  it("searches note bodies through the real host memory method", async () => {
    const command = vi.fn((frame: { type: string; query?: string }) => Effect.succeed({
      memorySearch: {
        query: frame.query,
        hits: [{ path: "USER.md", kind: "l1", line: 7, endLine: 7, excerpt: "A hidden apricot preference", matchKind: "fts", score: 1, revision: "r1", updatedAt: "2026-12-02T00:00:00Z" }],
        incomplete: false, incompleteReasons: [], scannedFiles: 1,
      },
    }));
    const wire = { command } as unknown as Parameters<typeof searchGoat2Memory>[0];
    const snapshot = { ...SAMPLE_SNAPSHOT, files: SAMPLE_SNAPSHOT.files.map((file) => ({ ...file, currentFacts: [], historyEntries: [] })) };
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot, actions: {
      onSearch: (query: string) => Effect.runPromise(searchGoat2Memory(wire, { query })),
    } });
    const input = el.querySelector('input[aria-label="Search memory"]') as HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "apricot");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { findButtonExact(el, "Search")?.click(); });
    expect(command).toHaveBeenCalledWith({ type: "memory_search", query: "apricot" });
    expect(el.textContent).toContain("A hidden apricot preference");
    expect(el.textContent).toContain("USER.md:7");
  });

  it("finds paths and titles case-insensitively without duplicating host hits", async () => {
    const onSearch = vi.fn().mockResolvedValue({ hits: [], incomplete: false });
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: { onSearch } });
    const input = el.querySelector('input[aria-label="Search memory"]') as HTMLInputElement;
    const search = async (term: string) => {
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, term);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => { findButtonExact(el, "Search")?.click(); });
    };
    await search("user.MD");
    expect(findButtonExact(el, "USER.md")).toBeDefined();
    expect(el.textContent).not.toContain("No matches found.");
    await search("OPS BOT");
    expect(findButtonExact(el, "bots/ops-bot/MEMORY.md")).toBeDefined();
    await search("BOTS/OPS");
    expect(findButtonExact(el, "bots/ops-bot/MEMORY.md")).toBeDefined();
    onSearch.mockResolvedValueOnce({ hits: [{ path: "USER.md", line: 7, endLine: 7, excerpt: "body hit" }], incomplete: false });
    await search("user.md");
    expect(findButtonExact(el, "USER.md")).toBeUndefined();
    expect(el.textContent).toContain("USER.md:7");
  });

  it("shows loading, retries errors, and marks incomplete results", async () => {
    let resolveSearch!: (result: { hits: []; incomplete: boolean }) => void;
    const pending = new Promise<{ hits: []; incomplete: boolean }>((resolve) => { resolveSearch = resolve; });
    const onSearch = vi.fn().mockRejectedValueOnce(new Error("offline")).mockReturnValueOnce(pending);
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: { onSearch } });
    const input = el.querySelector('input[aria-label="Search memory"]') as HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "missing");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => { findButtonExact(el, "Search")?.click(); });
    expect(el.textContent).toContain("Could not search memory. Please try again.");
    expect(el.textContent).not.toContain("No matches found.");
    await act(async () => { findButtonExact(el, "Try again")?.click(); });
    expect(el.textContent).toContain("Searching memory...");
    await act(async () => { resolveSearch({ hits: [], incomplete: true }); });
    expect(onSearch).toHaveBeenCalledTimes(2);
    expect(el.textContent).toContain("Search is incomplete. Some matches may be missing.");
    expect(el.textContent).toContain("No matches found.");
  });

  it("ignores an older search response after a later submission", async () => {
    type Result = { hits: { path: string; line: number; endLine: number; excerpt: string }[]; incomplete: boolean };
    let resolveOld!: (result: Result) => void;
    const old = new Promise<Result>((resolve) => { resolveOld = resolve; });
    const onSearch = vi.fn().mockReturnValueOnce(old).mockResolvedValueOnce({
      hits: [{ path: "USER.md", line: 2, endLine: 2, excerpt: "new result" }], incomplete: false,
    });
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: { onSearch } });
    const input = el.querySelector('input[aria-label="Search memory"]') as HTMLInputElement;
    for (const term of ["old", "new"]) {
      await act(async () => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, term);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => { findButtonExact(el, "Search")?.click(); });
    }
    await act(async () => { resolveOld({ hits: [{ path: "USER.md", line: 1, endLine: 1, excerpt: "old result" }], incomplete: false }); });
    expect(el.textContent).toContain("new result");
    expect(el.textContent).not.toContain("old result");
    await act(async () => { findButtonExact(el, "Clear")?.click(); });
    expect(el.textContent).not.toContain("new result");
  });

  it("offers retry when selected file content fails to load", async () => {
    const file = SAMPLE_SNAPSHOT.files[0]!;
    const onLoadFileHistory = vi.fn()
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValue({ ...file, contentLoaded: true });
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: { onLoadFileHistory } });
    await act(async () => {});
    expect(el.textContent).toContain("offline");
    const retry = findButton(el, "Try again");
    expect(retry).toBeDefined();
    await act(async () => retry?.click());
    expect(onLoadFileHistory).toHaveBeenCalledTimes(2);
    expect(el.textContent).toContain(file.currentFacts[0]);
  });

  it("maps live prompt reason codes to plain language", async () => {
    const el = await mountScreen({
      environmentId: TEST_ENV,
      snapshot: {
        ...SAMPLE_SNAPSHOT,
        effectivePromptSlots: [
          { slot: "User Profile", path: "USER.md", charsUsed: 0, charsBudget: 2000, truncatedChars: 0, included: false, reason: "excluded_shared_memory" },
          { slot: "Global Operating Rules", path: "MEMORY.md", charsUsed: 0, charsBudget: 2500, truncatedChars: 0, included: false, reason: "read_error" },
        ],
      },
    });
    expect(el.textContent).toContain("Shared account memory is excluded for this bot.");
    expect(el.textContent).toContain("Could not read this file");
    expect(el.textContent).not.toContain("excluded_shared_memory");
    expect(el.textContent).not.toContain("read_error");
  });

  it("shows history and retention without offering unavailable changes", async () => {
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT, actions: {} });
    await act(async () => { findButton(el, "History")?.click(); });
    expect(findButtonExact(el, "Revert")).toBeUndefined();
    expect(findButton(el, "View diff")).toBeDefined();
    await act(async () => { findButton(el, "Configure")?.click(); });
    expect(el.textContent).toContain("90 days");
    expect(findButtonExact(el, "30 days")).toBeUndefined();
  });
  it("keeps Configure to one control grammar: retention is a menu row between the switches (PHIL-05)", async () => {
    const onChangeRetention = vi.fn();
    const el = await mountScreen({
      environmentId: TEST_ENV,
      snapshot: SAMPLE_SNAPSHOT,
      actions: { onToggleMemory: vi.fn(), onToggleL1Approval: vi.fn(), onChangeRetention },
    });
    await act(async () => { findButton(el, "Configure")?.click(); });
    // The only segmented control left on the page is the Overview / History / Configure tab bar.
    const tabLabels = [...el.querySelectorAll('[role="tab"]')].map((node) => node.textContent);
    expect(tabLabels).toEqual(["Overview", "History", "Configure"]);
    const retentionRow = [...el.querySelectorAll("button")].find(
      (node) => node.getAttribute("aria-label") === "Keep daily notes, 90 days",
    );
    expect(retentionRow).toBeDefined();
    const thirty = findButtonExact(el, "30 days");
    expect(thirty?.getAttribute("role")).toBe("menuitem");
    expect(findButtonExact(el, "90 days")?.getAttribute("aria-checked")).toBe("true");
    await act(async () => { thirty?.click(); });
    expect(onChangeRetention).toHaveBeenCalledWith("30d");
  });
  it("holds the retention menu while a settings save is in flight", async () => {
    const onChangeRetention = vi.fn();
    const el = await mountScreen({
      environmentId: TEST_ENV,
      snapshot: SAMPLE_SNAPSHOT,
      actions: { onChangeRetention },
      settingsAccess: { busy: true, unavailableReason: null },
    });
    await act(async () => { findButton(el, "Configure")?.click(); });
    await act(async () => { findButtonExact(el, "30 days")?.click(); });
    expect(onChangeRetention).not.toHaveBeenCalled();
  });
  it("gives filter chips a 44 point minimum touch target", async () => {
    const el = await mountScreen({ environmentId: TEST_ENV, snapshot: SAMPLE_SNAPSHOT });
    const all = findButton(el, "All");
    expect(all?.className).toContain("min-h-11");
    expect(all?.className).toContain("min-w-11");
  });
  it("renders Overview tab with grouped files, Effective Prompt budgets, Remove, and Permanent Forget modal with .git warning", async () => {
    const onRemoveFile = vi.fn();
    const onPermanentForgetFile = vi.fn();
    const el = await mountScreen({
      environmentId: TEST_ENV,
      snapshot: SAMPLE_SNAPSHOT,
      actions: { onRemoveFile, onPermanentForgetFile },
    });

    expect(el.textContent).toContain("Overview");
    expect(el.textContent).toContain("History");
    expect(el.textContent).toContain("Configure");
    expect(el.textContent).toContain("USER.md");
    expect(el.textContent).toContain("412 / 2,000 chars");
    expect(el.textContent).toContain("890 / 2,500 chars");
    expect(el.textContent).toContain("Filing guide only; never injected on normal turns.");

    await act(async () => {
      findButton(el, "Permanent Forget...")?.click();
    });
    expect(el.textContent).toContain("Permanently forget this memory file?");
    expect(el.textContent).toContain("A .git folder was detected inside your memory directory.");
    expect(el.textContent).toContain("2/3 synced devices");

    await act(async () => {
      const confirmButtons = [...el.querySelectorAll("button")].filter(
        (button) => button.textContent?.trim() === "Permanent Forget",
      );
      confirmButtons.at(-1)?.click();
    });
    expect(onPermanentForgetFile).toHaveBeenCalledWith("USER.md");
  });

  it("renders History tab, expands accessible diff hiding updated metadata, and supports 1-click Revert", async () => {
    const onRevertRun = vi.fn(() => ({
      restoredCount: 1,
      skippedTombstoned: 0,
      mergedPaths: [],
    }));
    const el = await mountScreen({
      environmentId: TEST_ENV,
      snapshot: SAMPLE_SNAPSHOT,
      actions: { onRevertRun },
    });

    await act(async () => {
      findButton(el, "History")?.click();
    });
    expect(el.textContent).toContain("+3 facts added, 1 moved to History, 0 removed");

    await act(async () => {
      findButton(el, "View diff")?.click();
    });
    expect(el.textContent).toContain("Hiding 2 timestamp metadata lines");
    expect(el.textContent).toContain("+ Pen 2 memory sync connects trusted devices only.");
    expect(el.textContent).toContain("- Legacy sync placeholder");

    await act(async () => {
      findButtonExact(el, "Revert")?.click();
    });
    await act(async () => {
      findButton(el, "Confirm revert")?.click();
    });
    expect(onRevertRun).toHaveBeenCalledWith("run-dream-1");
    expect(el.textContent).toContain("Reverted 1 file(s).");
  });

  it("renders Configure tab controls and enforces zero forbidden jargon and zero em-dashes across all 3 tabs", async () => {
    const onDreamNow = vi.fn();
    const onCompact = vi.fn(() => 4096);
    const el = await mountScreen({
      environmentId: TEST_ENV,
      snapshot: SAMPLE_SNAPSHOT,
      actions: { onDreamNow, onCompact },
    });

    const tabTexts: string[] = [el.textContent ?? ""];
    for (const tabLabel of ["History", "Configure"] as const) {
      await act(async () => {
        findButton(el, tabLabel)?.click();
      });
      tabTexts.push(el.textContent ?? "");
    }

    expect(el.textContent).toContain("Memory & retention");
    expect(el.textContent).toContain("Consolidation (Dreaming)");
    expect(el.textContent).toContain("Local semantic search");
    expect(el.textContent).toContain("Sync across devices");
    expect(el.textContent).not.toContain("Pen 2");
    expect(el.textContent).toContain("Per-bot memory isolation");
    expect(el.textContent).toContain("Storage health");

    await act(async () => {
      findButton(el, "Dream now")?.click();
    });
    expect(onDreamNow).toHaveBeenCalledTimes(1);
    expect(el.textContent).toContain("Collect");
    expect(el.textContent).toContain("Consolidate");

    await act(async () => {
      findButton(el, "Compact")?.click();
    });
    expect(onCompact).toHaveBeenCalledTimes(1);
    expect(el.textContent).toContain("Compacted memory, freed 4.0 KB");

    for (const rendered of tabTexts) {
      expect(rendered).not.toMatch(FORBIDDEN_MEMORY_JARGON_PATTERN);
      expect(rendered).not.toContain("—");
    }

    const sourceText = fs.readFileSync(path.resolve(__dirname, "./MemoryV2Screen.tsx"), "utf8");
    expect(sourceText).not.toContain("—");
  });

  it("renders an honest unavailable screen with zero fake data when no live snapshot is connected, and refuses fake success without action handlers", async () => {
    const unavailableEl = await mountScreen({
      environmentId: TEST_ENV,
      snapshot: null,
      actions: null,
    });
    expect(unavailableEl.textContent).toContain("Memory is unavailable");
    expect(unavailableEl.textContent).not.toContain("89 MB");
    expect(unavailableEl.textContent).not.toContain("Dream now");

    const unwiredEl = await mountScreen({
      environmentId: TEST_ENV,
      initialTab: "configure",
      snapshot: SAMPLE_SNAPSHOT,
      actions: null,
    });
    const dreamBtn = findButton(unwiredEl, "Dream now");
    expect(dreamBtn).toBeUndefined();
    expect(unwiredEl.textContent).not.toContain("Consolidation started");
  });
});
