// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { penDiagnostics } from "./settings/machines/PenImplLabsRow.tsx";
import { SETTINGS_DEVELOPER_PATH } from "./settings/SettingsMode.tsx";
import { recordSendTrace, sendTraceDigest } from "./host/sendTrace.ts";
import { SETTINGS_GROUPS, settingsSection } from "./settings/SettingsNav.tsx";
import {
  LIVE_SETTINGS_SEARCH_ITEMS,
  searchSettings,
} from "./components/settings/settingsSearch.ts";
import { setGoat2Location } from "./npm-shims/tanstack-react-router.tsx";
import { formatDuration } from "./components/settings/diagnosticsDuration.ts";
import { toastManager } from "./components/ui/toast.tsx";
import {
  buildRedactedDiagnosticSnapshot,
  classifyProviderHealth,
  DIAGNOSTIC_BUNDLE_REQUEST,
  diagnosticBundleFileName,
  fetchDiagnosticBundle,
  resolveConnectionStatus,
  sanitizeDriverId,
  sanitizeTransportState,
  serializeRedactedDiagnosticSnapshot,
  summarizeProvidersByDriver,
  type DeveloperDiagnosticsData,
} from "./developerDiagnostics.ts";
import { DeveloperSettingsScreen } from "./DeveloperSettingsScreen.tsx";
import { V1I18n } from "./i18n.tsx";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// The live host the bundle button asks (null: demo / offline).
const bundleHostState = vi.hoisted(() => ({ base: null as string | null, token: null as string | null }));
vi.mock("./host/hostHttpBase.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./host/hostHttpBase.ts")>()),
  hostHttpBase: () => bundleHostState.base,
  hostAuthToken: () => bundleHostState.token,
}));

let cleanup: (() => void) | null = null;

function makeSampleData(overrides: Partial<DeveloperDiagnosticsData> = {}): DeveloperDiagnosticsData {
  return {
    transportState: "open",
    demoMode: false,
    desktop: true,
    everConnected: true,
    disconnectCount: 2,
    outboxLength: 1,
    fromCache: false,
    cardsCaughtUp: true,
    build: {
      commit: "6b9be62e7cc1234567890",
      branch: "goat2",
      builtAt: "2026-11-30T17:30:00Z",
      dirty: false,
    },
    store: {
      threads: 14,
      activeRunningThreads: 3,
      needsYouThreads: 2,
      queuedThreads: 1,
      failedThreads: 0,
      bots: 4,
      projects: 5,
      projectsAvailable: true,
    },
    providers: [
      { driver: "codex", enabled: true, installed: true, probeStatus: "ready", authStatus: "authenticated" },
      { driver: "codex", enabled: true, installed: true, probeStatus: "ready", authStatus: "authenticated" },
      { driver: "claudeAgent", enabled: true, installed: true, probeStatus: "warning", authStatus: "unauthenticated" },
      { driver: "omo", enabled: true, installed: true, probeStatus: "error", authStatus: "unknown" },
      { driver: "grok", enabled: false, installed: true, probeStatus: "ready", authStatus: "authenticated" },
    ],
    providersUnavailable: false,
    sessionUptimeMs: 12_500,
    capturedAt: "2026-11-30T17:45:00Z",
    ...overrides,
  };
}

beforeEach(() => {
  setGoat2Location({ pathname: SETTINGS_DEVELOPER_PATH, hash: "", search: {}, state: {} });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

function renderDeveloperScreen(
  data: DeveloperDiagnosticsData,
  onSnapshotCopied?: (json: string) => void,
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(DeveloperSettingsScreen, { data, ...(onSnapshotCopied ? { onSnapshotCopied } : {}) }),
      ),
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

describe("Settings › Developer", () => {
  it("names the Pen this machine runs and why it fell back, and keeps the detail out of the copied snapshot", () => {
    const status = { active: "go", source: "default", fallbackReason: "binaryMissing", fallbackDetail: "goat2-pen-rust not found in /x/bin" } as const;
    const data = makeSampleData({ pen: penDiagnostics(status) });
    const row = renderDeveloperScreen(data).querySelector("#developer-pen");
    expect(row?.textContent).toContain("This machine's connections run on goat2-pen.");
    expect(row?.textContent).toContain("This machine fell back to the Go version of Pen: this copy of GOAT has no Rust version");
    expect(row?.textContent).toContain("goat2-pen-rust not found in /x/bin");
    expect(serializeRedactedDiagnosticSnapshot(data)).not.toContain("/x/bin");
    cleanup?.();
    // a healthy default and an opt-out only name the program; without a report from the host there is no row
    expect(penDiagnostics({ active: "rust", source: "default" })).toEqual({ program: "goat2-pen-rust", noteKey: null, detail: null });
    expect(penDiagnostics({ active: "go", source: "setting" })).toEqual({ program: "goat2-pen", noteKey: null, detail: null });
    expect(renderDeveloperScreen(makeSampleData({})).querySelector("#developer-pen")).toBeNull();
  });

  it("resolves /settings/developer to live Security & System in SettingsNav and keeps it searchable in CommandPalette", () => {
    const entry = settingsSection(SETTINGS_DEVELOPER_PATH);
    expect(entry).not.toBeNull();
    expect(entry?.label).toBe("Security & System");
    expect(entry?.live).toBe(true);
    expect(
      SETTINGS_GROUPS.flatMap((g) => g.sections).some(
        (s) => s.path === entry?.path && s.live,
      ),
    ).toBe(true);

    const byDeveloper = searchSettings("developer", LIVE_SETTINGS_SEARCH_ITEMS);
    expect(byDeveloper.some((item) => item.to === SETTINGS_DEVELOPER_PATH)).toBe(true);

    const byDiagnostics = searchSettings("diagnostics", LIVE_SETTINGS_SEARCH_ITEMS);
    expect(byDiagnostics.some((item) => item.to === SETTINGS_DEVELOPER_PATH)).toBe(true);
  });

  it("resolves host connection status across connected, demo, connecting, and disconnected", () => {
    expect(resolveConnectionStatus({ transportState: "open", demoMode: false })).toBe("connected");
    expect(resolveConnectionStatus({ transportState: "open", demoMode: true })).toBe("demo");
    expect(resolveConnectionStatus({ transportState: "connecting", demoMode: false })).toBe("connecting");
    expect(resolveConnectionStatus({ transportState: "connecting", demoMode: true })).toBe("connecting");
    expect(resolveConnectionStatus({ transportState: "closed", demoMode: false })).toBe("disconnected");
    expect(resolveConnectionStatus({ transportState: "closed", demoMode: true })).toBe("disconnected");
  });

  it("summarizes provider health counts per driver accurately", () => {
    expect(
      classifyProviderHealth({
        driver: "claudeAgent",
        enabled: true,
        installed: true,
        probeStatus: "warning",
        authStatus: "unauthenticated",
      }),
    ).toBe("needsSignIn");

    const summary = summarizeProvidersByDriver(makeSampleData().providers);
    expect(summary.status).toBe("loaded");
    expect(summary.totals).toEqual({
      total: 5,
      enabled: 4,
      ready: 2,
      needsSignIn: 1,
      warning: 0,
      error: 1,
      disabled: 1,
    });
    expect(summary.byDriver.map((d) => d.driver)).toEqual(["claudeAgent", "codex", "grok", "omo"]);
    expect(summary.byDriver.find((d) => d.driver === "codex")).toEqual({
      driver: "codex",
      total: 2,
      ready: 2,
      needsSignIn: 0,
      warning: 0,
      error: 0,
      disabled: 0,
    });

    expect(summarizeProvidersByDriver(null).status).toBe("loading");
    expect(summarizeProvidersByDriver(null, true).status).toBe("unavailable");
  });

  it("strictly redacts secrets, prompts, credentials, emails, URLs, and file paths from diagnostic JSON", () => {
    const secrets = [
      "SUPER_SECRET_PROMPT_TEXT_12345",
      "sk-ant-api03-SECRETTOKEN9999",
      "Bearer eyJhbGciOiJIUzI1NiJ9.secret",
      "alice.private@corp.example.com",
      "/Users/alice/.ssh/id_ed25519",
      "ws://127.0.0.1:9999?token=topsecret",
      "https://oauth.example.com/callback?code=987654",
    ];

    const poisonedInput = {
      ...makeSampleData({
        build: {
          commit: "sk-ant-api03-SECRETTOKEN9999",
          branch: "https://oauth.example.com/callback?code=987654",
          builtAt: "not-a-timestamp /Users/alice/.ssh/id_ed25519",
          dirty: true,
        },
        providers: [
          {
            driver: "codex?token=topsecret",
            enabled: true,
            installed: true,
            probeStatus: "ready",
            authStatus: "authenticated",
            // Extra sensitive properties simulating an accidental raw object pass-through:
            email: "alice.private@corp.example.com",
            binaryPath: "/Users/alice/.ssh/id_ed25519",
            message: "Bearer eyJhbGciOiJIUzI1NiJ9.secret",
            authorizationUrl: "https://oauth.example.com/callback?code=987654",
          } as unknown as NonNullable<DeveloperDiagnosticsData["providers"]>[number],
        ],
      }),
      // Extra poisoned top-level fields:
      prompt: "SUPER_SECRET_PROMPT_TEXT_12345",
      token: "sk-ant-api03-SECRETTOKEN9999",
      wsUrl: "ws://127.0.0.1:9999?token=topsecret",
      workspaceRoot: "/Users/alice/.ssh/id_ed25519",
    } as DeveloperDiagnosticsData;

    const json = serializeRedactedDiagnosticSnapshot(poisonedInput, "2026-11-30T17:50:00Z");
    const parsed = JSON.parse(json) as ReturnType<typeof buildRedactedDiagnosticSnapshot>;

    expect(parsed.schemaVersion).toBe(1);
    expect(parsed.redacted).toBe(true);
    expect(parsed.build.commit).toBeNull();
    expect(parsed.build.branch).toBeNull();
    expect(parsed.build.builtAt).toBeNull();
    expect(parsed.providers.byDriver[0]?.driver).toBe("unknown");

    for (const secret of secrets) {
      expect(json).not.toContain(secret);
    }
  });

  it("rejects adversarial emails, absolute paths, API keys, and JWTs in build.branch", () => {
    const adversarialBranches = [
      "alice.private@corp.example.com",
      "/Users/alice/.ssh/id_ed25519",
      "sk-ant-api03-SECRETTOKEN9999",
      "feature/sk-proj-secret123456",
      "ghp_1234567890abcdefghijklmnop",
      "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.sig",
      "AIzaSyDummyKeyValue123456",
      "feature/",
      "a//b",
      "../etc/passwd",
    ];

    for (const branch of adversarialBranches) {
      const json = serializeRedactedDiagnosticSnapshot(
        makeSampleData({
          build: {
            commit: "6b9be62e7cc",
            branch,
            builtAt: "2026-11-30T17:30:00Z",
            dirty: false,
          },
        }),
        "2026-11-30T17:50:00Z",
      );
      const parsed = JSON.parse(json) as ReturnType<typeof buildRedactedDiagnosticSnapshot>;
      expect(parsed.build.branch).toBeNull();
      expect(json).not.toContain(branch);
    }

    const valid = buildRedactedDiagnosticSnapshot(
      makeSampleData({
        build: {
          commit: "6b9be62e7cc",
          branch: "feat/developer-diag_v1.2",
          builtAt: "2026-11-30T17:30:00Z",
          dirty: false,
        },
      }),
      "2026-11-30T17:50:00Z",
    );
    expect(valid.build.branch).toBe("feat/developer-diag_v1.2");
  });

  it("enforces strict runtime allowlists for driver IDs and transportState without throwing", () => {
    expect(sanitizeDriverId("codex")).toBe("codex");
    expect(sanitizeDriverId("acpRegistry")).toBe("acpRegistry");
    expect(sanitizeDriverId("sk-proj-secret-driver-key")).toBe("unknown");
    expect(sanitizeDriverId(null)).toBe("unknown");
    expect(sanitizeDriverId(42)).toBe("unknown");

    expect(sanitizeTransportState("open")).toBe("open");
    expect(sanitizeTransportState("sk-live-transport-secret")).toBe("closed");
    expect(sanitizeTransportState(undefined)).toBe("closed");

    const poisoned = makeSampleData({
      transportState: "sk-live-transport-secret" as DeveloperDiagnosticsData["transportState"],
      providers: [
        {
          driver: "sk-proj-secret-driver-key",
          enabled: true,
          installed: true,
          probeStatus: "ready",
          authStatus: "authenticated",
        },
        {
          driver: null as unknown as string,
          enabled: true,
          installed: true,
          probeStatus: "ready",
          authStatus: "authenticated",
        },
      ],
    });

    const json = serializeRedactedDiagnosticSnapshot(poisoned, "2026-11-30T17:50:00Z");
    const parsed = JSON.parse(json) as ReturnType<typeof buildRedactedDiagnosticSnapshot>;

    expect(parsed.runtime.transportState).toBe("closed");
    expect(parsed.runtime.connectionStatus).toBe("disconnected");
    expect(parsed.providers.byDriver).toEqual([
      {
        driver: "unknown",
        total: 2,
        ready: 2,
        needsSignIn: 0,
        warning: 0,
        error: 0,
        disabled: 0,
      },
    ]);
    expect(json).not.toContain("sk-live-transport-secret");
    expect(json).not.toContain("sk-proj-secret-driver-key");
  });

  it("renders live connection, store, build, and provider health without a planned host telemetry placeholder", () => {
    const container = renderDeveloperScreen(makeSampleData());

    expect(container.querySelector('[data-testid="developer-connection-badge"]')?.textContent).toBe("Connected");
    expect(container.querySelector('[data-testid="stat-host-status"]')?.textContent).toContain("Connected");
    expect(container.querySelector('[data-testid="stat-disconnect-count"]')?.textContent).toContain("2");
    expect(container.querySelector('[data-testid="stat-outbox-length"]')?.textContent).toContain("1");
    expect(container.querySelector('[data-testid="stat-view-uptime"]')?.textContent).toContain("12.5 s");

    expect(container.querySelector('[data-testid="stat-store-threads"]')?.textContent).toContain("14");
    expect(container.querySelector('[data-testid="stat-store-running"]')?.textContent).toContain("3");
    expect(container.querySelector('[data-testid="stat-store-bots"]')?.textContent).toContain("4");
    expect(container.querySelector('[data-testid="stat-store-projects"]')?.textContent).toContain("5");

    expect(container.querySelector('[data-testid="stat-build-commit"]')?.textContent).toContain("6b9be62");
    expect(container.querySelector('[data-testid="stat-build-branch"]')?.textContent).toContain("goat2");
    expect(container.querySelector('[data-testid="stat-build-dirty"]')?.textContent).toContain("Clean");

    expect(container.querySelector('[data-testid="stat-providers-ready"]')?.textContent).toContain("2");
    expect(container.querySelector('[data-testid="stat-providers-signin"]')?.textContent).toContain("1");
    expect(container.querySelector('[data-testid="stat-providers-error"]')?.textContent).toContain("1");
    expect(container.querySelector('[data-testid="stat-providers-disabled"]')?.textContent).toContain("1");

    const table = container.querySelector('[data-testid="developer-provider-table"]');
    expect(table).not.toBeNull();
    expect(table?.querySelector('[data-provider-driver="codex"]')?.textContent).toContain("Codex");
    expect(table?.querySelector('[data-provider-driver="claudeAgent"]')?.textContent).toContain("Claude");

    expect(container.querySelector("#developer-host-telemetry")).toBeNull();
    expect(container.querySelector('[data-testid="developer-p6h-notice"]')).toBeNull();
    expect(container.textContent).not.toContain("Planned host telemetry");
  });

  it("copies a strictly redacted diagnostic JSON snapshot on click", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const onCopied = vi.fn();
    const container = renderDeveloperScreen(makeSampleData(), onCopied);
    const button = container.querySelector<HTMLButtonElement>('[data-testid="developer-copy-json"]');
    expect(button).not.toBeNull();
    recordSendTrace({ clientRequestId: "abcdefgh-6-abc123", stage: "target_gate", targetResolved: false });

    await act(async () => {
      button!.click();
      await Promise.resolve();
    });

    expect(writeText).toHaveBeenCalledTimes(1);
    expect(onCopied).toHaveBeenCalledTimes(1);
    const copied = writeText.mock.calls[0]![0] as string;
    const parsed = JSON.parse(copied) as ReturnType<typeof buildRedactedDiagnosticSnapshot>;
    expect(parsed.redacted).toBe(true);
    expect(parsed.sendTrace).toContainEqual(expect.objectContaining({ requestDigest: sendTraceDigest("abcdefgh-6-abc123"), stage: "target_gate", targetResolved: false }));
    expect(copied).not.toContain("abcdefgh-6-abc123");
    expect(parsed.runtime.connectionStatus).toBe("connected");
    expect(parsed.runtime.disconnectCount).toBe(2);
    expect(parsed.runtime.outboxLength).toBe(1);
    expect(parsed.build.commit).toBe("6b9be62e7cc1234567890");
    expect(parsed.store.threads).toBe(14);
    expect(parsed.store.activeRunningThreads).toBe(3);
    expect(parsed.providers.totals.ready).toBe(2);
    expect(parsed.telemetryScope.hostProcessTelemetry).toBe("planned_p6_h");
  });

  it("shows an error toast and does not fire onSnapshotCopied when clipboard copy fails", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("Clipboard permission denied"));
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    const execCommandSpy = vi.fn().mockReturnValue(false);
    Object.defineProperty(document, "execCommand", {
      configurable: true,
      value: execCommandSpy,
    });
    const consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const toastSpy = vi.spyOn(toastManager, "add");

    const onCopied = vi.fn();
    const container = renderDeveloperScreen(makeSampleData(), onCopied);
    const button = container.querySelector<HTMLButtonElement>('[data-testid="developer-copy-json"]');
    expect(button).not.toBeNull();

    await act(async () => {
      button!.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(writeText).toHaveBeenCalledTimes(1);
    expect(onCopied).not.toHaveBeenCalled();
    expect(button!.textContent).toContain("Copy diagnostic JSON");
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not copy diagnostic JSON",
      }),
    );
    expect(consoleErrorSpy).toHaveBeenCalled();
  });

  it("keeps provider names whole and reads like the other settings: no capitals, no monospace figures, no boxed states", () => {
    const container = renderDeveloperScreen(makeSampleData());
    const rows = [...container.querySelectorAll<HTMLElement>("[data-provider-driver]")];
    expect(rows.length).toBeGreaterThan(0);
    for (const row of rows) expect(row.querySelector("td")?.classList.contains("whitespace-nowrap")).toBe(true);
    // The id is shown only where it says more than the name.
    expect(container.querySelector('[data-provider-driver="codex"] td')?.textContent).toBe("Codex");
    expect(container.querySelector('[data-provider-driver="claudeAgent"] td')?.textContent).toBe("ClaudeclaudeAgent");
    expect(container.querySelector(".uppercase, .font-mono, [data-slot=badge]")).toBeNull();
    expect(container.querySelector('[data-testid="stat-providers-error"] [data-stat-dot="danger"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="stat-providers-ready"] [data-stat-dot]')).toBeNull();
  });

  it("renders per-driver warning counts so status cells sum accurately to Total", () => {
    const container = renderDeveloperScreen(
      makeSampleData({
        providers: [
          { driver: "acpRegistry", enabled: true, installed: true, probeStatus: "ready", authStatus: "authenticated" },
          { driver: "acpRegistry", enabled: true, installed: true, probeStatus: "warning", authStatus: "authenticated" },
        ],
      }),
    );

    const headers = [...container.querySelectorAll('[data-testid="developer-provider-table"] thead th')].map((th) =>
      th.textContent?.trim(),
    );
    expect(headers).toEqual(["Driver", "Ready", "Needs sign-in", "Warning", "Error", "Disabled", "Total"]);

    const acpRow = container.querySelector('[data-provider-driver="acpRegistry"]');
    const cells = [...(acpRow?.querySelectorAll("td") ?? [])].slice(1).map((td) => Number(td.textContent?.trim()));
    // [ready, needsSignIn, warning, error, disabled, total]
    expect(cells).toEqual([1, 0, 1, 0, 0, 2]);
  });

  it("handles missing build metadata and loading/unavailable providers cleanly", () => {
    const container = renderDeveloperScreen(
      makeSampleData({
        demoMode: true,
        desktop: false,
        build: null,
        providers: null,
        providersUnavailable: true,
      }),
    );

    expect(container.querySelector('[data-testid="developer-connection-badge"]')?.textContent).toBe("Demo");
    expect(container.querySelector('[data-testid="stat-build-commit"]')?.textContent).toContain("—");
    expect(container.querySelector('[data-testid="developer-providers-unavailable"]')).not.toBeNull();
  });

  it("preserves verbatim lifted GOAT 1 diagnostic formatting utilities", () => {
    expect(formatDuration(450)).toBe("450 ms");
    expect(formatDuration(2_500)).toBe("2.50 s");
  });
});

describe("Settings › Developer in Korean", () => {
  afterEach(() => setWebLocaleForTest(null));

  it("renders section titles, stat labels and counts from the GOAT 2 catalog", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const container = renderDeveloperScreen(makeSampleData());
    const text = container.textContent ?? "";
    expect(text).toContain("연결 및 런타임");
    expect(text).toContain("실시간 스토어 수");
    expect(text).toContain("확인 필요 2개");
    expect(text).toContain("프로바이더 상태");
    expect(text).not.toContain("Connection & runtime");
  });
});

describe("Settings › Developer diagnostic bundle (.zip)", () => {
  function zipResponse(disposition: string | null, contentType = "application/zip", status = 200): Response {
    const headers = new Headers({ "content-type": contentType });
    if (disposition) headers.set("content-disposition", disposition);
    return new Response(new Blob([new Uint8Array([0x50, 0x4b, 0x05, 0x06])]), { status, headers });
  }

  it("posts the fixed host-diagnostics request with the bearer token and keeps the host's file name", async () => {
    const fetchImpl = vi.fn(async () => zipResponse('attachment; filename="goat-diagnostics-GOAT-AB12.zip"'));
    const result = await fetchDiagnosticBundle("http://127.0.0.1:4000/", "tok", fetchImpl as unknown as typeof fetch);
    expect(result.ok && result.fileName).toBe("goat-diagnostics-GOAT-AB12.zip");
    const [url, init] = fetchImpl.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:4000/diagnostics/problem-report.zip");
    expect(init.method).toBe("POST");
    expect((init.headers as Record<string, string>).Authorization).toBe("Bearer tok");
    expect(JSON.parse(init.body as string)).toEqual(DIAGNOSTIC_BUNDLE_REQUEST);
    expect(DIAGNOSTIC_BUNDLE_REQUEST).toMatchObject({ includeThreadOutline: false, includeRedactedTranscript: false });
  });

  it("reports why there is no bundle: refused, not a zip, or no host", async () => {
    const refused = await fetchDiagnosticBundle("http://h", "t", (async () => zipResponse(null, "application/json", 401)) as unknown as typeof fetch);
    expect(refused).toEqual({ ok: false, reason: "refused", status: 401 });
    const notZip = await fetchDiagnosticBundle("http://h", "t", (async () => zipResponse(null, "text/html")) as unknown as typeof fetch);
    expect(notZip).toEqual({ ok: false, reason: "not_zip" });
    const down = await fetchDiagnosticBundle("http://h", "t", (async () => {
      throw new TypeError("Failed to fetch");
    }) as unknown as typeof fetch);
    expect(down).toEqual({ ok: false, reason: "unreachable" });
    const cutOff = zipResponse(null);
    vi.spyOn(cutOff, "blob").mockRejectedValue(new TypeError("network error"));
    const broken = await fetchDiagnosticBundle("http://h", "t", (async () => cutOff) as unknown as typeof fetch);
    expect(broken).toEqual({ ok: false, reason: "unreachable" });
  });

  it("never saves under a name the host did not send as a plain .zip", () => {
    const now = new Date("2026-12-12T03:04:05Z");
    expect(diagnosticBundleFileName('attachment; filename="../../evil.zip"', now)).toBe("goat-diagnostics-20261212-030405.zip");
    expect(diagnosticBundleFileName('attachment; filename="report.exe"', now)).toBe("goat-diagnostics-20261212-030405.zip");
    expect(diagnosticBundleFileName(null, now)).toBe("goat-diagnostics-20261212-030405.zip");
    expect(diagnosticBundleFileName('attachment; filename="goat-diagnostics-x_1.zip"', now)).toBe("goat-diagnostics-x_1.zip");
  });

  it("is disabled without a live host and downloads the host's bundle on click", async () => {
    bundleHostState.base = null;
    bundleHostState.token = null;
    let container = renderDeveloperScreen(makeSampleData());
    let button = container.querySelector<HTMLButtonElement>('[data-testid="developer-download-bundle"]');
    expect(button?.disabled).toBe(true);
    expect(button?.title).toBe("Connect to a host to download a diagnostic bundle.");
    cleanup?.();
    cleanup = null;

    bundleHostState.base = "http://127.0.0.1:4000";
    bundleHostState.token = "tok";
    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValue(zipResponse('attachment; filename="goat-diagnostics-GOAT-AB12.zip"'));
    const created: string[] = [];
    Object.defineProperty(URL, "createObjectURL", { configurable: true, value: () => "blob:bundle" });
    Object.defineProperty(URL, "revokeObjectURL", { configurable: true, value: () => {} });
    const clicks = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      created.push(`${this.download} ${this.href}`);
    });
    container = renderDeveloperScreen(makeSampleData());
    button = container.querySelector<HTMLButtonElement>('[data-testid="developer-download-bundle"]');
    expect(button?.disabled).toBe(false);
    expect(button?.textContent).toContain("Download diagnostic bundle");
    await act(async () => {
      button!.click();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(clicks).toHaveBeenCalledTimes(1);
    expect(created).toEqual(["goat-diagnostics-GOAT-AB12.zip blob:bundle"]);
  });

  it("shows an error toast when the host refuses the bundle", async () => {
    bundleHostState.base = "http://127.0.0.1:4000";
    bundleHostState.token = "tok";
    vi.spyOn(globalThis, "fetch").mockResolvedValue(zipResponse(null, "application/json", 503));
    const toastSpy = vi.spyOn(toastManager, "add");
    const container = renderDeveloperScreen(makeSampleData());
    const button = container.querySelector<HTMLButtonElement>('[data-testid="developer-download-bundle"]');
    await act(async () => {
      button!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "error",
        title: "Could not download the diagnostic bundle",
        description: "The host refused the request (HTTP 503).",
      }),
    );
  });
});
