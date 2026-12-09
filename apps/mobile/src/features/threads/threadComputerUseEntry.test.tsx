import {
  EnvironmentId,
  OrchestrationV2TurnItemJson,
  ThreadId,
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2TurnItem,
} from "@goat/contracts";
import type { ComputerUseRun } from "@goat/client-runtime/work-log/computer-use";
import * as Schema from "effect/Schema";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { AssetUrlState } from "../../state/asset-url-state";

const mocks = vi.hoisted(() => ({
  assetStateByAttachment: new Map<string, AssetUrlState>(),
  refreshByAttachment: new Map<string, ReturnType<typeof vi.fn<() => Promise<string | null>>>>(),
  imageErrorHandlers: new Map<string, () => void>(),
  gtCalls: [] as Array<string>,
  computerUseCardProps: vi.fn(),
  historyForItemProps: vi.fn(),
}));

vi.mock("react-native", () => ({
  View: (props: {
    children?: ReactNode;
    className?: string;
    style?: unknown;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { busy?: boolean; disabled?: boolean };
  }) => (
    <div
      data-class={props.className}
      data-style={props.style ? JSON.stringify(props.style) : undefined}
      role={props.accessibilityRole}
      aria-label={props.accessibilityLabel}
      aria-busy={props.accessibilityState?.busy}
    >
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    className?: string;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityRole?: string;
    accessibilityLabel?: string;
    accessibilityState?: { busy?: boolean; disabled?: boolean };
  }) => (
    <button
      type="button"
      data-class={props.className}
      data-role={props.accessibilityRole}
      aria-label={props.accessibilityLabel}
      aria-busy={props.accessibilityState?.busy}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));

vi.mock("expo-image", () => ({
  Image: (props: {
    source: { uri?: string };
    onError?: () => void;
  }) => {
    const uri = props.source?.uri ?? "";
    if (props.onError) {
      mocks.imageErrorHandlers.set(uri, props.onError);
    }
    return <img src={uri} alt="" onError={props.onError} />;
  },
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; className?: string }) => (
    <span data-class={props.className}>{props.children}</span>
  ),
}));

vi.mock("../../components/ui/SurfaceUseIcons", () => ({
  BrowserUseIcon: () => <span data-surface-icon="browser" />,
  ComputerUseIcon: () => <span data-surface-icon="computer" />,
  PhoneUseIcon: () => <span data-surface-icon="phone" />,
  SurfaceUseIcon: (props: { surface: string }) => <span data-surface-icon={props.surface} />,
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <i data-symbol={props.name} />,
}));

vi.mock("../../components/ui/NativePresentation", () => ({
  PresentationSource: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("../../i18n/I18nProvider", () => ({
  useGT: () => (source: string, options?: Readonly<Record<string, unknown>>) => {
    mocks.gtCalls.push(source);
    if (!options) return source;
    return source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) => {
      const value = options[key];
      return value === undefined || value === null ? match : String(value);
    });
  },
}));

vi.mock("../../state/assets", () => ({
  useAssetUrlState: (
    _environmentId: EnvironmentId | null,
    resource: { _tag: string; attachmentId?: string } | null,
  ): AssetUrlState => {
    const id = resource?._tag === "attachment" ? (resource.attachmentId ?? "") : "";
    return mocks.assetStateByAttachment.get(id) ?? { _tag: "Loading" };
  },
  useRefreshAssetUrl: (
    _environmentId: EnvironmentId | null,
    resource: { _tag: string; attachmentId?: string } | null,
  ) => {
    const id = resource?._tag === "attachment" ? (resource.attachmentId ?? "") : "";
    let fn = mocks.refreshByAttachment.get(id);
    if (!fn) {
      fn = vi.fn<() => Promise<string | null>>().mockResolvedValue(null);
      mocks.refreshByAttachment.set(id, fn);
    }
    return fn;
  },
}));

vi.mock("./ThreadComputerUseCard", () => ({
  ThreadComputerUseCard: (props: Record<string, unknown>) => {
    mocks.computerUseCardProps(props);
    return <div data-testid="computer-use-card">COMPUTER_USE_CARD</div>;
  },
}));

vi.mock("./ThreadComputerUseHistory", () => ({
  ThreadComputerUseHistoryForItem: (props: Record<string, unknown>) => {
    mocks.historyForItemProps(props);
    return <div data-testid="computer-use-history">COMPUTER_USE_HISTORY</div>;
  },
}));

import {
  extractSafeHostname,
  extractScreenCellImages,
  formatScreenCellDuration,
  parseScreenCellEntry,
  sanitizeScreenCellDiagnostic,
  sanitizeScreenCellImageUri,
  sanitizeScreenCellTitle,
  SCREEN_CELL_MAX_IMAGES,
} from "./screenCellPresentation";
import { threadComputerUseEntry } from "./threadComputerUseEntry";

const decodeItem = Schema.decodeUnknownSync(OrchestrationV2TurnItemJson);
const ENV_ID = EnvironmentId.make("environment:test");
const THREAD_ID = ThreadId.make("thread:test");

function makeDynamicToolItem(overrides: {
  id?: string;
  toolName?: string | null;
  title?: string | null;
  status?: "pending" | "running" | "waiting" | "completed" | "failed" | "cancelled";
  input?: unknown;
  output?: unknown;
  toolSummary?: string;
}): OrchestrationV2TurnItem {
  return decodeItem({
    id: overrides.id ?? "sc-1",
    type: "dynamic_tool",
    threadId: THREAD_ID,
    runId: "run-1",
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: overrides.status ?? "completed",
    title: overrides.title ?? null,
    toolName: overrides.toolName === undefined ? "screen_run" : overrides.toolName,
    input: overrides.input ?? { action: "observe", engine: "aside" },
    output: overrides.output ?? {
      cellStatus: "completed",
      durationMs: 240,
      images: [],
    },
    ...(overrides.toolSummary !== undefined ? { toolSummary: overrides.toolSummary } : {}),
    startedAt: "2026-12-02T10:00:00.000Z",
    completedAt: "2026-12-02T10:00:01.000Z",
    updatedAt: "2026-12-02T10:00:01.000Z",
  });
}

function makeProjectedRow(item: OrchestrationV2TurnItem): OrchestrationV2ProjectedTurnItem {
  return {
    id: item.id,
    item,
    sourceThreadId: THREAD_ID,
    sourceItemId: item.id,
    sourceOrdinal: 0,
    inherited: false,
    handoffId: null,
    handoffOrdinal: null,
  } as unknown as OrchestrationV2ProjectedTurnItem;
}

describe("parseScreenCellEntry and pure helpers", () => {
  it("maps all ScreenCell statuses and action kinds cleanly", () => {
    const statusCases = [
      { cellStatus: "completed", itemStatus: "completed", expected: "completed" },
      { cellStatus: "running", itemStatus: "running", expected: "running" },
      { cellStatus: "failed", itemStatus: "failed", expected: "failed" },
      { cellStatus: "deadline", itemStatus: "failed", expected: "failed" },
      { cellStatus: "resource_exhausted", itemStatus: "failed", expected: "failed" },
      { cellStatus: "blocked", itemStatus: "failed", expected: "blocked" },
      { cellStatus: "denied", itemStatus: "failed", expected: "blocked" },
      { cellStatus: "stopped", itemStatus: "cancelled", expected: "cancelled" },
      { cellStatus: "cancelled", itemStatus: "cancelled", expected: "cancelled" },
    ] as const;

    for (const testCase of statusCases) {
      const model = parseScreenCellEntry(
        makeDynamicToolItem({
          status: testCase.itemStatus,
          output: { cellStatus: testCase.cellStatus, durationMs: 120, images: [] },
        }),
      );
      expect(model?.status).toBe(testCase.expected);
    }

    expect(
      parseScreenCellEntry(
        makeDynamicToolItem({ status: "running", output: { durationMs: 120, images: [] } }),
      )?.status,
    ).toBe("running");

    const actionCases = [
      ["open", "Open page"],
      ["observe", "Inspect page"],
      ["input", "Interact with page"],
      ["launch", "Launch app"],
      ["mixed", "Run browser step"],
      ["click", "Click"],
      ["type", "Type"],
      ["navigate", "Navigate"],
      ["capture", "Capture screen"],
      ["scroll", "Scroll"],
      ["inspect", "Inspect page"],
      ["unknown_action", "Run browser step"],
    ] as const;

    for (const [action, expectedTitle] of actionCases) {
      const model = parseScreenCellEntry(
        makeDynamicToolItem({
          title: null,
          input: { action, engine: "aside" },
        }),
      );
      expect(model?.title).toBe(expectedTitle);
      expect(model?.usesActionFallbackTitle).toBe(true);
    }
  });

  it("extracts safe site hostnames, app labels, and readable browser/desktop engine names", () => {
    expect(
      extractSafeHostname("https://user:pass@docs.example.com/settings?token=secret123#frag"),
    ).toBeNull();
    expect(extractSafeHostname("https://user:pass@docs.example.com/settings")).toBeNull();
    expect(
      extractSafeHostname("https://docs.example.com/settings?tab=billing#top"),
    ).toBe("docs.example.com");
    expect(extractSafeHostname("javascript:alert(1)")).toBeNull();

    const siteModel = parseScreenCellEntry(
      makeDynamicToolItem({
        input: { action: "open", url: "https://app.example.com/dashboard?view=compact" },
      }),
    );
    expect(siteModel?.targetLabel).toBe("app.example.com");
    expect(siteModel?.targetKind).toBe("site");

    const appModel = parseScreenCellEntry(
      makeDynamicToolItem({
        input: { action: "launch", appName: "Safari" },
      }),
    );
    expect(appModel?.targetLabel).toBe("Safari");
    expect(appModel?.targetKind).toBe("app");

    const browserModel = parseScreenCellEntry(
      makeDynamicToolItem({
        input: { action: "observe", engine: "builtin" },
      }),
    );
    expect(browserModel?.targetLabel).toBe("Browser");
    expect(browserModel?.targetKind).toBe("browser");

    const desktopModel = parseScreenCellEntry(
      makeDynamicToolItem({
        input: { action: "click", engine: "desktop" },
      }),
    );
    expect(desktopModel?.targetLabel).toBe("Desktop");
    expect(desktopModel?.targetKind).toBe("desktop");
  });

  it("formats durations cleanly and ignores non-positive or non-finite values", () => {
    expect(formatScreenCellDuration(240)).toBe("240 ms");
    expect(formatScreenCellDuration(1420)).toBe("1.4 s");
    expect(formatScreenCellDuration(72_000)).toBe("1m 12s");
    expect(formatScreenCellDuration(0)).toBeNull();
    expect(formatScreenCellDuration(-10)).toBeNull();
    expect(formatScreenCellDuration(Number.NaN)).toBeNull();
  });

  it("sanitizes internal metacopy, JSON dumps, secrets, and stack traces", () => {
    expect(sanitizeScreenCellTitle("screen_run")).toBeNull();
    expect(sanitizeScreenCellTitle("mcp__goat__goat_screen_run")).toBeNull();
    expect(sanitizeScreenCellTitle("screen_cell")).toBeNull();
    expect(sanitizeScreenCellTitle("dynamic_tool")).toBeNull();
    expect(sanitizeScreenCellTitle('{"action":"click"}')).toBeNull();
    expect(sanitizeScreenCellTitle("Bearer sk-secretvalue123456789")).toBeNull();
    expect(sanitizeScreenCellTitle("Typed password=supersecret")).toBeNull();
    expect(sanitizeScreenCellTitle("Open billing settings")).toBe("Open billing settings");

    expect(
      sanitizeScreenCellDiagnostic(
        "Element is not visible\n    at clickElement (/app/runner.ts:42:10)",
      ),
    ).toBe("Element is not visible");
    expect(sanitizeScreenCellDiagnostic("Failed with token=abc123456789")).toBeNull();
    expect(sanitizeScreenCellDiagnostic("screen_cell failed in dynamic_tool")).toBeNull();
  });

  it("validates image URIs and caps ScreenCell images at SCREEN_CELL_MAX_IMAGES (4)", () => {
    expect(sanitizeScreenCellImageUri("https://host/api/assets/1.png")).toBe(
      "https://host/api/assets/1.png",
    );
    expect(sanitizeScreenCellImageUri("file:///tmp/screen.png")).toBe("file:///tmp/screen.png");
    expect(sanitizeScreenCellImageUri("javascript:alert(1)")).toBeNull();
    expect(sanitizeScreenCellImageUri("data:image/svg+xml;base64,PHN2Zz4=")).toBeNull();

    const images = extractScreenCellImages([
      { attachmentId: "bad id with spaces!", mimeType: "image/png", width: 800, height: 600 },
      { attachmentId: "img-1", mimeType: "image/png", width: 1280, height: 800 },
      { attachmentId: "img-1", mimeType: "image/png", width: 1280, height: 800 },
      { attachmentId: "img-2", mimeType: "image/jpeg", width: 1024, height: 768 },
      { attachmentId: "img-3", mimeType: "image/png", width: 800, height: 600 },
      { attachmentId: "img-4", mimeType: "image/png", width: 800, height: 600 },
      { attachmentId: "img-5", mimeType: "image/png", width: 800, height: 600 },
    ]);
    expect(SCREEN_CELL_MAX_IMAGES).toBe(4);
    expect(images.map((image) => image.attachmentId)).toEqual(["img-1", "img-2", "img-3", "img-4"]);
    expect(images[1]?.mimeType).toBe("image/jpeg");
  });

  it("returns null for non-ScreenCell tools and unstructured legacy calls", () => {
    expect(
      parseScreenCellEntry(
        makeDynamicToolItem({
          toolName: "cua-driver.click",
          input: { x: 10, y: 20 },
          output: {},
        }),
      ),
    ).toBeNull();
    expect(
      parseScreenCellEntry(
        makeDynamicToolItem({
          toolName: "goat_screen_run",
          input: { code: "return 1;" },
          output: "ok",
        }),
      ),
    ).toBeNull();
  });
});

describe("threadComputerUseEntry rendering", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mocks.assetStateByAttachment.clear();
    mocks.refreshByAttachment.clear();
    mocks.imageErrorHandlers.clear();
    mocks.gtCalls.length = 0;
    mocks.computerUseCardProps.mockReset();
    mocks.historyForItemProps.mockReset();
    container = document.createElement("div");
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
  });

  it("returns null when collapsed", () => {
    const row = makeProjectedRow(makeDynamicToolItem({ title: "Open billing page" }));
    const result = threadComputerUseEntry(ENV_ID, row, undefined, "completed", false);
    expect(result).toBeNull();
  });

  it("keeps screen captures hidden while a completed ScreenCell row is collapsed", () => {
    mocks.assetStateByAttachment.set("sc-inline-0", {
      _tag: "Success",
      url: "file:///cache/sc-inline-0.png",
      expiresAt: Date.now() + 60_000,
    });
    const row = makeProjectedRow(
      makeDynamicToolItem({
        title: "Tap Settings on the phone",
        input: { action: "input", engine: "phone" },
        output: {
          cellStatus: "completed",
          durationMs: 310,
          images: [{ attachmentId: "sc-inline-0", mimeType: "image/png", width: 1170, height: 2532 }],
        },
      }),
    );
    expect(threadComputerUseEntry(ENV_ID, row, undefined, "completed", false, vi.fn())).toBeNull();
  });

  it("renders ThreadScreenCellCard with its screen captures once expanded and opens preview on tap", () => {
    mocks.assetStateByAttachment.set("sc-inline-0", {
      _tag: "Success",
      url: "file:///cache/sc-inline-0.png",
      expiresAt: Date.now() + 60_000,
    });
    const onPressPreview = vi.fn();
    const row = makeProjectedRow(
      makeDynamicToolItem({
        title: "Inspect checkout page",
        input: { action: "observe", engine: "aside" },
        output: {
          cellStatus: "completed",
          durationMs: 310,
          images: [{ attachmentId: "sc-inline-0", mimeType: "image/png", width: 1280, height: 800 }],
        },
      }),
    );

    act(() => {
      root.render(threadComputerUseEntry(ENV_ID, row, undefined, "completed", true, onPressPreview));
    });

    const img = container.querySelector('img[src="file:///cache/sc-inline-0.png"]');
    expect(img).not.toBeNull();
    const previewButton = container.querySelector(
      'button[aria-label="Open screen capture 1"]',
    ) as HTMLButtonElement | null;
    expect(previewButton).not.toBeNull();

    act(() => {
      previewButton?.click();
    });
    expect(onPressPreview).toHaveBeenCalledTimes(1);
    expect(onPressPreview.mock.calls[0]?.[0]).toMatchObject({
      kind: "image",
      resource: { _tag: "attachment", attachmentId: "sc-inline-0" },
    });
  });

  it("renders an active liveView trigger on ThreadScreenCellCard even when collapsed and invokes onOpenLiveView", () => {
    const onOpenLiveView = vi.fn();
    const row = makeProjectedRow(
      makeDynamicToolItem({
        title: "Open browser page",
        status: "running",
        input: { action: "open", engine: "aside" },
        output: { cellStatus: "running", durationMs: 0, images: [] },
      }),
    );

    act(() => {
      root.render(
        threadComputerUseEntry(ENV_ID, row, undefined, "inProgress", false, undefined, {
          active: true,
          kind: "browser",
          onOpenLiveView,
        }),
      );
    });

    const liveButton = container.querySelector(
      'button[aria-label="Open live view"]',
    ) as HTMLButtonElement | null;
    expect(liveButton).not.toBeNull();
    expect(liveButton?.getAttribute("data-class")).toContain("min-h-[44px]");

    act(() => {
      liveButton?.click();
    });
    expect(onOpenLiveView).toHaveBeenCalledTimes(1);
  });

  it("renders ThreadScreenCellCard with safe title, target, localized status, duration, and zero metacopy", () => {
    const row = makeProjectedRow(
      makeDynamicToolItem({
        title: "Open billing settings",
        toolName: "screen_run",
        input: { action: "open", url: "https://billing.example.com/plans?session=abc" },
        output: {
          cellStatus: "completed",
          durationMs: 1500,
          images: [],
        },
      }),
    );

    act(() => {
      root.render(threadComputerUseEntry(ENV_ID, row, undefined, "completed", true));
    });

    const text = container.textContent ?? "";
    expect(text).toContain("Open billing settings");
    expect(text).toContain("billing.example.com");
    expect(text).toContain("Completed");
    expect(text).toContain("1.5 s");
    expect(text).not.toContain("screen_run");
    expect(text).not.toContain("screen_cell");
    expect(text).not.toContain("dynamic_tool");
    expect(text).not.toContain("session=abc");
    expect(mocks.gtCalls).toContain("Completed");
  });

  it("renders loading skeleton, loaded thumbnail with >=44pt touch target & preview tap, and error + Retry refresh", async () => {
    mocks.assetStateByAttachment.set("img-loading", { _tag: "Loading" });
    mocks.assetStateByAttachment.set("img-ready", {
      _tag: "Success",
      url: "https://host.example/assets/ready.png",
      expiresAt: Date.now() + 60_000,
    });
    mocks.assetStateByAttachment.set("img-failed", {
      _tag: "Failure",
      reason: "failed",
    });
    const retryMock = vi
      .fn<() => Promise<string | null>>()
      .mockResolvedValue("https://host.example/assets/recovered.png");
    mocks.refreshByAttachment.set("img-failed", retryMock);

    const onPressPreview = vi.fn();
    const row = makeProjectedRow(
      makeDynamicToolItem({
        title: "Verify checkout screen",
        input: { action: "capture", engine: "aside" },
        output: {
          cellStatus: "completed",
          durationMs: 320,
          images: [
            { attachmentId: "img-loading", mimeType: "image/png", width: 1280, height: 800 },
            { attachmentId: "img-ready", mimeType: "image/png", width: 1280, height: 800 },
            { attachmentId: "img-failed", mimeType: "image/jpeg", width: 1280, height: 800 },
          ],
        },
      }),
    );

    act(() => {
      root.render(
        threadComputerUseEntry(ENV_ID, row, undefined, "completed", true, onPressPreview),
      );
    });

    // 1. Loading skeleton
    const skeleton = container.querySelector('[role="progressbar"]');
    expect(skeleton).not.toBeNull();
    expect(skeleton?.getAttribute("aria-label")).toBe("Loading screen capture 1");

    // 2. Loaded thumbnail with >=44pt touch target and preview tap
    const previewButton = container.querySelector(
      'button[aria-label="Open screen capture 2"]',
    ) as HTMLButtonElement | null;
    expect(previewButton).not.toBeNull();
    expect(previewButton?.getAttribute("data-class")).toContain("min-h-[44px]");
    expect(previewButton?.getAttribute("data-class")).toContain("min-w-[44px]");

    act(() => {
      previewButton?.click();
    });
    expect(onPressPreview).toHaveBeenCalledTimes(1);
    expect(onPressPreview.mock.calls[0]?.[0]).toMatchObject({
      kind: "image",
      environmentId: ENV_ID,
      name: "Screen capture 2",
      resource: {
        _tag: "attachment",
        attachmentId: "img-ready",
      },
    });

    // 3. Error tile + >=44pt Retry button triggering refresh and recovering
    expect(container.textContent).toContain("Preview unavailable");
    const retryButton = container.querySelector(
      'button[aria-label="Retry screen capture 3"]',
    ) as HTMLButtonElement | null;
    expect(retryButton).not.toBeNull();
    expect(retryButton?.getAttribute("data-class")).toContain("min-h-[44px]");
    expect(retryButton?.getAttribute("data-class")).toContain("min-w-[44px]");

    await act(async () => {
      retryButton?.click();
      await Promise.resolve();
    });

    expect(retryMock).toHaveBeenCalledTimes(1);
    const recoveredImg = container.querySelector(
      'img[src="https://host.example/assets/recovered.png"]',
    );
    expect(recoveredImg).not.toBeNull();
    expect(mocks.gtCalls).toContain("Preview unavailable");
    expect(mocks.gtCalls).toContain("Retry");
  });

  it("renders a diagnostic alert banner on failed and blocked ScreenCells", () => {
    const failedRow = makeProjectedRow(
      makeDynamicToolItem({
        title: "Submit order form",
        status: "failed",
        input: { action: "input", engine: "aside" },
        output: {
          cellStatus: "deadline",
          durationMs: 5000,
          images: [],
        },
      }),
    );

    act(() => {
      root.render(threadComputerUseEntry(ENV_ID, failedRow, undefined, "failed", true));
    });

    const alert = container.querySelector('[role="alert"]');
    expect(alert).not.toBeNull();
    expect(alert?.textContent).toContain("Step timed out before finishing.");
    expect(container.textContent).toContain("Failed");

    const blockedRow = makeProjectedRow(
      makeDynamicToolItem({
        title: null,
        status: "failed",
        input: { action: "click", engine: "desktop" },
        output: {
          cellStatus: "blocked",
          durationMs: 120,
          images: [],
        },
      }),
    );

    act(() => {
      root.render(threadComputerUseEntry(ENV_ID, blockedRow, undefined, "declined", true));
    });

    expect(container.textContent).toContain("Click");
    expect(container.textContent).toContain("Desktop");
    expect(container.textContent).toContain("Blocked");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "Step was blocked by permissions or focus.",
    );
  });

  it("delegates non-ScreenCell ComputerUseRun to ThreadComputerUseCard and other items to ThreadComputerUseHistoryForItem", () => {
    const cuaItem = makeDynamicToolItem({
      toolName: "cua-driver.click",
      input: { x: 100, y: 200 },
      output: {},
    });
    const cuaRow = makeProjectedRow(cuaItem);
    const run: ComputerUseRun = {
      tool: "click",
      summary: "Click at 100, 200",
      target: "Safari",
      app: { name: "Safari" },
    };

    act(() => {
      root.render(threadComputerUseEntry(ENV_ID, cuaRow, run, "completed", true));
    });
    expect(container.textContent).toContain("COMPUTER_USE_CARD");
    expect(mocks.computerUseCardProps).toHaveBeenCalledTimes(1);

    const browserOnlyItem = makeDynamicToolItem({
      toolName: "goat.preview_click",
      input: {},
      output: {},
    });
    const browserOnlyRow = makeProjectedRow(browserOnlyItem);

    act(() => {
      root.render(threadComputerUseEntry(ENV_ID, browserOnlyRow, undefined, "completed", true));
    });
    expect(container.textContent).toContain("COMPUTER_USE_HISTORY");
    expect(mocks.historyForItemProps).toHaveBeenCalledTimes(1);
  });
});
