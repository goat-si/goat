// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { DevImportReport, DevImportStatus } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { DevImportOfferBanner } from "./DevImportOfferBanner.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

async function flushMacrotasks(ms = 20): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function requireEl<T extends Element>(root: ParentNode, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (!found) {
    throw new Error(`Expected element matching selector: ${selector}`);
  }
  return found;
}

async function mountBanner(options?: {
  readonly status?: DevImportStatus;
  readonly report?: DevImportReport;
  readonly latency?: number;
}) {
  const fake = new FakeHost(demoWorld(), {
    connect: "open",
    latency: options?.latency ?? 0,
    now: () => "2026-12-03T09:00:00.000Z",
  });
  if (options?.status) {
    fake.enableDevImportScene(options.status, options.report);
  }
  const client = new HostClient(fake, {
    outbox: memoryStorage(),
    cache: null,
    demo: "dev-import-banner-test",
  });

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  act(() => {
    root.render(
      <HostProvider
        value={{
          client,
          now: () => new Date("2026-12-03T09:00:00.000Z"),
          desktop: true,
          build: null,
        }}
      >
        <DevImportOfferBanner />
      </HostProvider>,
    );
  });

  cleanups.push(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    client.close();
  });

  await flushMacrotasks(options?.latency ? options.latency + 25 : 25);
  return { container, fake, client };
}

beforeEach(() => {
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    cleanup();
  }
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("DevImportOfferBanner", () => {
  it("stays hidden when host_status omits devImport or offerPrompt is false", async () => {
    const absent = await mountBanner();
    expect(absent.container.querySelector("[data-dev-import-banner]")).toBeNull();

    const notOffered = await mountBanner({
      status: { available: true, offerPrompt: false },
    });
    expect(notOffered.container.querySelector("[data-dev-import-banner]")).toBeNull();
  });

  it("renders on fresh Nightly, imports from Dev, shows summary, and closes on Done", async () => {
    const report: DevImportReport = {
      settings: "imported",
      providerInstances: "imported",
      providerInstancesImported: 3,
      projects: "imported",
      projectsImported: 2,
      projectsSkipped: 1,
      approvedSetupScripts: "skipped_existing",
      approvedSetupScriptsImported: 0,
    };
    const { container, fake } = await mountBanner({
      status: { available: true, offerPrompt: true },
      report,
    });

    const banner = requireEl<HTMLElement>(container, "[data-dev-import-banner]");
    expect(banner.textContent).toContain("GOAT 2 (Dev) found on this machine");
    expect(banner.textContent).toContain("Import settings from GOAT 2 (Dev)");

    const importBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-dev-import-action="import"]',
    );
    expect(importBtn.textContent?.trim()).toBe("Import settings from GOAT 2 (Dev)");

    await act(async () => {
      importBtn.click();
    });
    await flushMacrotasks();

    expect(fake.received.some((frame) => frame.type === "import_from_dev")).toBe(true);

    // Banner remains mounted after offerPrompt flips false so the user can review the summary.
    const summaryBanner = requireEl<HTMLElement>(container, "[data-dev-import-banner]");
    const summary = requireEl<HTMLElement>(container, "[data-dev-import-summary]");
    expect(summaryBanner.textContent).toContain("Import complete");
    expect(summary.textContent).toContain("Settings");
    expect(summary.textContent).toContain("Imported");
    expect(summary.textContent).toContain("Provider instances");
    expect(summary.textContent).toContain("3 imported");
    expect(summary.textContent).toContain("Projects");
    expect(summary.textContent).toContain("2 re-registered (1 skipped)");
    expect(summary.textContent).toContain("Approved setup scripts");
    expect(summary.textContent).toContain("Already configured (kept)");
    expect(summary.textContent).toContain(
      "Secrets, provider logins, Pen state, threads, and worktrees were left untouched.",
    );

    const doneBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-dev-import-action="done"]',
    );
    await act(async () => {
      doneBtn.click();
    });

    expect(container.querySelector("[data-dev-import-banner]")).toBeNull();
  });

  it("disables buttons and displays Importing state while import_from_dev is in flight", async () => {
    const { container, client } = await mountBanner({
      status: { available: true, offerPrompt: true },
    });

    let resolveCommand: ((value: Awaited<ReturnType<HostClient["command"]>>) => void) | null = null;
    vi.spyOn(client, "command").mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveCommand = resolve;
        }),
    );

    const importBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-dev-import-action="import"]',
    );
    const dismissBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-dev-import-action="dismiss"]',
    );

    await act(async () => {
      importBtn.click();
    });

    expect(importBtn.disabled).toBe(true);
    expect(dismissBtn.disabled).toBe(true);
    expect(importBtn.textContent?.trim()).toBe("Importing…");

    await act(async () => {
      resolveCommand?.({
        type: "command_result",
        reqId: "req-1",
        ok: true,
        value: {
          devImport: {
            settings: "imported",
            providerInstances: "not_found",
            providerInstancesImported: 0,
            projects: "not_found",
            projectsImported: 0,
            projectsSkipped: 0,
            approvedSetupScripts: "not_found",
            approvedSetupScriptsImported: 0,
          },
        },
      });
      await Promise.resolve();
    });

    expect(container.querySelector("[data-dev-import-summary]")).not.toBeNull();
  });

  it("calls dismiss_dev_import_offer and hides the banner when clicking Not now", async () => {
    const { container, fake } = await mountBanner({
      status: { available: true, offerPrompt: true },
    });

    const dismissBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-dev-import-action="dismiss"]',
    );
    expect(dismissBtn.textContent?.trim()).toBe("Not now");

    await act(async () => {
      dismissBtn.click();
    });
    await flushMacrotasks();

    expect(fake.received.some((frame) => frame.type === "dismiss_dev_import_offer")).toBe(true);
    expect(container.querySelector("[data-dev-import-banner]")).toBeNull();
  });

  it("shows an inline error alert when import_from_dev fails and keeps the banner open", async () => {
    const { container, client } = await mountBanner({
      status: { available: true, offerPrompt: true },
    });

    vi.spyOn(client, "command").mockResolvedValue({
      type: "command_result",
      reqId: "req-err",
      ok: false,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "GOAT 2 (Dev) folder could not be read.",
        retryable: false,
      },
    });

    const importBtn = requireEl<HTMLButtonElement>(
      container,
      'button[data-dev-import-action="import"]',
    );
    await act(async () => {
      importBtn.click();
    });
    await flushMacrotasks();

    const alert = requireEl<HTMLElement>(container, '[data-dev-import-banner] [role="alert"]');
    expect(alert.textContent).toContain("GOAT 2 (Dev) folder could not be read.");
    expect(container.querySelector("[data-dev-import-summary]")).toBeNull();
    expect(importBtn.disabled).toBe(false);
  });

  it("shows a known host error in the interface language", async () => {
    setWebLocaleForTest("ko");
    const { container, client } = await mountBanner({
      status: { available: true, offerPrompt: true },
    });
    vi.spyOn(client, "command").mockResolvedValue({
      type: "command_result",
      reqId: "req-timeout",
      ok: false,
      error: {
        code: "unavailable",
        reason: "not_available",
        message: "Timed out waiting for the host to respond.",
        retryable: false,
      },
    });

    await act(async () => {
      requireEl<HTMLButtonElement>(container, 'button[data-dev-import-action="import"]').click();
    });
    await flushMacrotasks();

    expect(requireEl(container, '[data-dev-import-banner] [role="alert"]').textContent?.trim()).toBe(
      "호스트 응답을 기다리다 시간이 초과됐어요.",
    );
  });
});
