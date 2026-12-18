// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import ja from "../../i18n/translations/ja.json";
import ko from "../../i18n/translations/ko.json";

const CATALOGS: Readonly<Record<string, Readonly<Record<string, string>>>> = { ko, ja };

const mocks = vi.hoisted(() => ({
  loadSnapshot: vi.fn(),
  readFile: vi.fn(),
  loadCmd: Symbol("loadCmd"),
  readCmd: Symbol("readCmd"),
  locale: "en" as "en" | "ko" | "ja",
}));

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    accessibilityLabel?: string;
    className?: string;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      className={props.className}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../lib/backHandler", () => ({
  useHardwareBack: () => {},
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner" />,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) => {
    const catalog = CATALOGS[mocks.locale];
    const template = catalog
      ? (catalog[hashSource({ source, dataFormat: "ICU" })] ?? source)
      : source;
    return vars
      ? template.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : template;
  },
}));
vi.mock("@goat2/client-runtime/state/runtime", () => ({
  createEnvironmentCommand: (_runtime: unknown, spec: unknown) => spec,
}));
vi.mock("../../connection/runtime", () => ({
  connectionAtomRuntime: {},
}));
vi.mock("./hostMemoryClient", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./hostMemoryClient")>();
  return {
    ...actual,
    loadHostMemorySnapshotCommand: mocks.loadCmd,
    readHostMemoryFileCommand: mocks.readCmd,
  };
});
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: symbol) => (cmd === mocks.loadCmd ? mocks.loadSnapshot : mocks.readFile),
}));

import { HostMemoryBrowser } from "./HostMemoryBrowser";
import { HostMemoryLocalError, isHostMemoryUnavailableError } from "./hostMemoryClient";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const ENV = EnvironmentId.make("env-mac");

async function renderBrowser(props: {
  connected?: boolean;
  supported?: boolean;
  searchQuery?: string;
  onBrowseFiles?: () => void;
} = {}) {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => {
    root.render(
      <HostMemoryBrowser
        environmentId={ENV}
        machineLabel="Mac Studio"
        connected={props.connected ?? true}
        supported={props.supported}
        searchQuery={props.searchQuery ?? ""}
        onBrowseFiles={props.onBrowseFiles}
      />,
    );
  });
  return {
    host,
    reconnect: async () => {
      for (const connected of [false, true]) await act(async () => root.render(
        <HostMemoryBrowser environmentId={ENV} machineLabel="Mac Studio" connected={connected}
          supported={connected} searchQuery="" />
      ));
    },
    unmount: () => {
      act(() => root.unmount());
    },
  };
}

describe("HostMemoryBrowser", () => {
  beforeEach(() => {
    mocks.loadSnapshot.mockReset();
    mocks.readFile.mockReset();
  });

  it("loads real host memory folders and files, drills into folders, and reads file contents", async () => {
    mocks.loadSnapshot.mockResolvedValue(
      AsyncResult.success({
        available: true,
        status: {
          enabled: true,
          syncEnabled: true,
          deviceId: "dev-1",
          fileCount: 2,
          conflictCount: 0,
          tombstoneCount: 0,
          indexState: "ready",
          budget: {
            filesBytes: 1024,
            filesTargetBytes: 10_000,
            filesHardBytes: 20_000,
            historyBytes: 0,
            indexBytes: 0,
            syncJournalBytes: 0,
            syncJournalTargetBytes: 10_000,
            syncJournalHardBytes: 20_000,
            inboxOps: 0,
            inboxBytes: 0,
            overTarget: false,
            overHardCap: false,
          },
          sync: {
            enabled: true,
            protocolVersion: 1,
            localSeq: 0,
            journalOps: 0,
            journalBytes: 0,
            inboxOps: 0,
            snapshotNeeded: false,
            peers: [],
          },
          updatedAt: "2026-12-01T12:00:00.000Z",
        },
        files: [
          {
            path: "MEMORY.md",
            kind: "memory",
            bytes: 2048,
            revision: "rev-1",
            updatedAt: "2026-12-01T12:00:00.000Z",
            synced: true,
            virtualMerged: false,
            hasConflict: false,
          },
          {
            path: "projects/goat2.md",
            kind: "project",
            bytes: 512,
            revision: "rev-2",
            updatedAt: "2026-12-01T12:00:00.000Z",
            synced: true,
            virtualMerged: false,
            hasConflict: false,
          },
        ],
      }),
    );
    mocks.readFile.mockResolvedValue(
      AsyncResult.success({
        path: "projects/goat2.md",
        kind: "project",
        content: "# Project Notes\nReal memory content.",
        revision: "rev-2",
        bytes: 512,
        updatedAt: "2026-12-01T12:00:00.000Z",
        synced: true,
        virtualMerged: false,
        conflicts: [],
      }),
    );

    const { host, unmount, reconnect } = await renderBrowser();
    expect(host.textContent).toContain("2 memory files");
    expect(host.textContent).toContain("projects");
    expect(host.textContent).toContain("MEMORY.md");
    // Rows are separated by spacing and the pressed tint, not a rule under every row (PHIL-01).
    for (const label of ["projects", "MEMORY.md"]) {
      const row = host.querySelector(`button[aria-label="${label}"]`);
      expect(row?.className, label).toContain("active:bg-row-hover");
      expect(row?.className.split(/\s+/), label).not.toContain("border-b");
    }

    const folderButton = host.querySelector('button[aria-label="projects"]') as HTMLButtonElement;
    await act(async () => {
      folderButton.click();
    });
    expect(host.textContent).toContain("goat2.md");

    const fileButton = host.querySelector(
      'button[aria-label="projects/goat2.md"]',
    ) as HTMLButtonElement;
    await act(async () => {
      fileButton.click();
    });
    expect(host.textContent).toContain("Real memory content.");
    await reconnect();
    expect(host.textContent).toContain("Real memory content.");
    expect(mocks.readFile).toHaveBeenCalledTimes(2);
    unmount();
  });

  it("renders error state with retry and recovers cleanly", async () => {
    mocks.loadSnapshot
      .mockResolvedValueOnce(AsyncResult.failure(Cause.fail(new Error("Host busy"))))
      .mockResolvedValueOnce(
        AsyncResult.success({ available: true, status: null, files: [] }),
      );

    const { host, unmount } = await renderBrowser();
    expect(host.querySelector('[data-testid="host-memory-error"]')).not.toBeNull();
    expect(host.textContent).toContain("Host busy");

    const retryButton = host.querySelector(
      'button[aria-label="Retry loading memory"]',
    ) as HTMLButtonElement;
    await act(async () => {
      retryButton.click();
    });
    expect(host.querySelector('[data-testid="host-memory-empty"]')).not.toBeNull();
    expect(mocks.loadSnapshot).toHaveBeenCalledTimes(2);
    unmount();
  });

  it("shows honest unavailable card with Browse files when host_memory is disabled or host returns not_authorized", async () => {
    const onBrowseFiles = vi.fn();
    const { host: unsupportedHost, unmount: unmountUnsupported } = await renderBrowser({
      supported: false,
      onBrowseFiles,
    });

    expect(mocks.loadSnapshot).not.toHaveBeenCalled();
    expect(unsupportedHost.querySelector('[data-testid="host-memory-unavailable"]')).not.toBeNull();
    expect(unsupportedHost.textContent).toContain("Memory is managed on Mac Studio");
    expect(unsupportedHost.textContent).toContain(
      "Remote memory browsing is not enabled on this host. Switch to Files to inspect workspace folders.",
    );
    const browseBtn = unsupportedHost.querySelector(
      'button[aria-label="Browse files"]',
    ) as HTMLButtonElement | null;
    expect(browseBtn).not.toBeNull();
    act(() => {
      browseBtn?.click();
    });
    expect(onBrowseFiles).toHaveBeenCalledTimes(1);
    unmountUnsupported();

    // Also verifies unavailable snapshot (e.g. from not_authorized / permission_denied) renders cleanly.
    mocks.loadSnapshot.mockResolvedValueOnce(
      AsyncResult.success({ available: false, status: null, files: [] }),
    );
    const { host: deniedHost, unmount: unmountDenied } = await renderBrowser({ onBrowseFiles });
    expect(deniedHost.querySelector('[data-testid="host-memory-unavailable"]')).not.toBeNull();
    expect(deniedHost.querySelector('[data-testid="host-memory-error"]')).toBeNull();
    unmountDenied();

    expect(isHostMemoryUnavailableError({ code: "permission_denied", reason: "not_authorized" })).toBe(true);
    expect(isHostMemoryUnavailableError(new Error("this command is not allowed on a phone connection"))).toBe(true);
    expect(isHostMemoryUnavailableError(new Error("forbidden"))).toBe(true);
    expect(isHostMemoryUnavailableError(new Error("Host busy"))).toBe(false);
  });
});

describe("HostMemoryBrowser readable labels and reader", () => {
  beforeEach(() => {
    mocks.loadSnapshot.mockReset();
    mocks.readFile.mockReset();
  });

  it("leads rows with the host title and hides frontmatter and fact comments in the reader", async () => {
    mocks.loadSnapshot.mockResolvedValue(
      AsyncResult.success({
        available: true,
        status: null,
        files: [
          {
            path: "threads/thr_bade9072c41e.md",
            kind: "thread",
            bytes: 300,
            revision: "rev-1",
            updatedAt: "2026-12-06T12:00:00.000Z",
            synced: false,
            virtualMerged: false,
            hasConflict: false,
            title: "Release checklist review",
          },
          {
            path: "threads/untitled.md",
            kind: "thread",
            bytes: 10,
            revision: "rev-2",
            updatedAt: "2026-12-06T12:00:00.000Z",
            synced: false,
            virtualMerged: false,
            hasConflict: false,
          },
        ],
      }),
    );
    mocks.readFile.mockResolvedValue(
      AsyncResult.success({
        path: "threads/thr_bade9072c41e.md",
        kind: "thread",
        content: [
          "---",
          "id: 01JE9X2K8M4P7Q9R1S3T5V7W09",
          "title: Release checklist review",
          "---",
          "",
          "# Release checklist review",
          "",
          "## Current",
          "<!-- fact:release.ci observed:2026-12-06 src:user -->",
          "- Run fast CI on the exact PR head.",
          "",
          "## History",
          "<!-- fact:release.ci observed:2026-11-20 superseded:2026-12-06 src:user -->",
          "- [2026-11-20] Waited for full CI.",
          "",
          "```sh",
          "<!-- literal in code -->",
          "```",
        ].join("\n"),
        revision: "rev-1",
        bytes: 300,
        updatedAt: "2026-12-06T12:00:00.000Z",
        synced: false,
        virtualMerged: false,
        conflicts: [],
      }),
    );

    const { host, unmount } = await renderBrowser();
    await act(async () => {
      (host.querySelector('button[aria-label="threads"]') as HTMLButtonElement).click();
    });
    expect(host.textContent).toContain("Release checklist review");
    expect(host.textContent).toContain("thr_bade9072c41e.md");
    expect(host.querySelector('button[aria-label="threads/untitled.md"]')?.textContent).toContain("untitled.md");

    await act(async () => {
      (
        host.querySelector(
          'button[aria-label="Release checklist review, threads/thr_bade9072c41e.md"]',
        ) as HTMLButtonElement
      ).click();
    });
    const title = host.querySelector('[data-testid="host-memory-reader-title"]');
    expect(title?.textContent).toBe("Release checklist reviewthreads/thr_bade9072c41e.md");
    const body = host.querySelector('[data-testid="host-memory-reader-body"]')?.textContent ?? "";
    expect(body).not.toContain("fact:");
    expect(body).not.toContain("01JE9X2K8M4P7Q9R1S3T5V7W09");
    expect(body).not.toContain("Release checklist review");
    expect(body).toContain("• Run fast CI on the exact PR head.2026-12-06user");
    expect(body).toContain("• [2026-11-20] Waited for full CI.2026-11-20Replaced 2026-12-06user");
    expect(body).toContain("<!-- literal in code -->");
    unmount();
  });

  it("translates typed local memory errors in ko and ja while preserving arbitrary host error details", async () => {
    try {
      mocks.locale = "ko";
      mocks.loadSnapshot.mockResolvedValue(
        AsyncResult.failure(Cause.fail(new HostMemoryLocalError("not_connected"))),
      );
      const koView = await renderBrowser();
      expect(koView.host.querySelector('[data-testid="host-memory-error"]')?.textContent).toContain(
        "머신이 연결되어 있지 않습니다.",
      );
      koView.unmount();

      mocks.locale = "ja";
      mocks.loadSnapshot.mockResolvedValue(
        AsyncResult.failure(Cause.fail(new HostMemoryLocalError("not_connected"))),
      );
      const jaView = await renderBrowser();
      expect(jaView.host.querySelector('[data-testid="host-memory-error"]')?.textContent).toContain(
        "マシンが接続されていません。",
      );
      jaView.unmount();

      mocks.locale = "ko";
      mocks.loadSnapshot.mockResolvedValue(
        AsyncResult.failure(Cause.fail(new Error("EACCES: custom host detail"))),
      );
      const rawView = await renderBrowser();
      expect(rawView.host.querySelector('[data-testid="host-memory-error"]')?.textContent).toContain(
        "EACCES: custom host detail",
      );
      rawView.unmount();
    } finally {
      mocks.locale = "en";
    }
  });

  it("pins folder and reader back buttons outside ScrollView and drops late read results after Back", async () => {
    mocks.loadSnapshot.mockResolvedValue(
      AsyncResult.success({
        available: true,
        status: null,
        files: [
          {
            path: "projects/goat2.md",
            kind: "project",
            bytes: 512,
            revision: "rev-2",
            updatedAt: "2026-12-01T12:00:00.000Z",
            synced: true,
            virtualMerged: false,
            hasConflict: false,
          },
        ],
      }),
    );
    const pendingRead = Promise.withResolvers<unknown>();
    mocks.readFile.mockReturnValueOnce(pendingRead.promise);

    const { host, unmount } = await renderBrowser();
    const folderBtn = host.querySelector<HTMLButtonElement>('button[aria-label="projects"]');
    expect(folderBtn).not.toBeNull();
    await act(async () => folderBtn!.click());

    const folderHeader = host.querySelector('[data-testid="host-memory-folder-pinned-header"]');
    const browserScroll = host.querySelector('[data-testid="host-memory-browser-scroll"]');
    const folderBack = host.querySelector<HTMLButtonElement>('button[aria-label="Back to all memory folders"]');
    expect(folderHeader?.contains(folderBack!)).toBe(true);
    expect(browserScroll?.contains(folderBack!)).toBe(false);

    const fileBtn = host.querySelector<HTMLButtonElement>('button[aria-label*="projects/goat2.md"]');
    expect(fileBtn).not.toBeNull();
    await act(async () => fileBtn!.click());

    const readerHeader = host.querySelector('[data-testid="host-memory-reader-pinned-header"]');
    const readerScroll = host.querySelector('[data-testid="host-memory-reader-scroll"]');
    const readerBack = host.querySelector<HTMLButtonElement>('button[aria-label="Back to memory list"]');
    expect(readerHeader?.contains(readerBack!)).toBe(true);
    expect(readerScroll?.contains(readerBack!)).toBe(false);

    // Go back while read is still in-flight; resolving afterwards must not reopen the reader.
    await act(async () => readerBack!.click());
    expect(host.querySelector('[data-testid="host-memory-reader"]')).toBeNull();

    await act(async () => {
      pendingRead.resolve(
        AsyncResult.success({
          path: "projects/goat2.md",
          kind: "project",
          content: "# Late body",
          revision: "rev-2",
          bytes: 512,
          updatedAt: "2026-12-01T12:00:00.000Z",
          synced: true,
          virtualMerged: false,
          conflicts: [],
        }),
      );
    });
    expect(host.querySelector('[data-testid="host-memory-reader"]')).toBeNull();
    unmount();
  });
});
