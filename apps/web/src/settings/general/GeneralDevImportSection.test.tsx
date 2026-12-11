// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../../surfaces.ts";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import type { DevImportReport, DevImportStatus } from "../../host/wire.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { GeneralDevImportSection } from "./GeneralDevImportSection.tsx";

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

async function mountSection(options?: {
  readonly status?: DevImportStatus;
  readonly report?: DevImportReport;
}) {
  const fake = new FakeHost(demoWorld(), {
    connect: "open",
    now: () => "2026-12-03T09:00:00.000Z",
  });
  if (options?.status) {
    fake.enableDevImportScene(options.status, options.report);
  }
  const client = new HostClient(fake, {
    outbox: memoryStorage(),
    cache: null,
    demo: "general-dev-import-section-test",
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
        <V1I18n>
          <GeneralDevImportSection />
        </V1I18n>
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

  await flushMacrotasks(25);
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

describe("GeneralDevImportSection", () => {
  it("returns null when devImport is absent or unavailable", async () => {
    const absent = await mountSection();
    expect(absent.container.querySelector("[data-dev-import-settings]")).toBeNull();
    expect(absent.container.querySelector("#import-from-dev")).toBeNull();

    const unavailable = await mountSection({
      status: { available: false, offerPrompt: false },
    });
    expect(unavailable.container.querySelector("[data-dev-import-settings]")).toBeNull();
  });

  it("renders when available even if offerPrompt is false, runs import_from_dev, and displays imported + skipped summary", async () => {
    const report: DevImportReport = {
      settings: "skipped_existing",
      providerInstances: "imported",
      providerInstancesImported: 2,
      projects: "imported",
      projectsImported: 3,
      projectsSkipped: 2,
      approvedSetupScripts: "not_found",
      approvedSetupScriptsImported: 0,
    };
    const { container, fake } = await mountSection({
      status: { available: true, offerPrompt: false },
      report,
    });

    const sectionWrapper = requireEl<HTMLElement>(container, "[data-dev-import-settings]");
    expect(sectionWrapper.querySelector("#import-from-dev")).not.toBeNull();
    expect(sectionWrapper.querySelector("#import-from-dev-action")).not.toBeNull();
    expect(sectionWrapper.textContent).toContain("Import from GOAT 2 (Dev)");

    const buttonWrap = requireEl<HTMLElement>(container, "[data-dev-import-settings-button]");
    const button = requireEl<HTMLButtonElement>(buttonWrap, "button");
    expect(button.textContent?.trim()).toBe("Import settings from GOAT 2 (Dev)");

    await act(async () => {
      button.click();
    });
    await flushMacrotasks();

    expect(fake.received.some((frame) => frame.type === "import_from_dev")).toBe(true);

    const summary = requireEl<HTMLElement>(container, "[data-dev-import-summary]");
    expect(summary.textContent).toContain("Import complete");
    expect(summary.textContent).toContain("Settings");
    expect(summary.textContent).toContain("Already configured (kept)");
    expect(summary.textContent).toContain("Provider instances");
    expect(summary.textContent).toContain("2 imported");
    expect(summary.textContent).toContain("Projects");
    expect(summary.textContent).toContain("3 re-registered (2 skipped)");
    expect(summary.textContent).toContain("Approved setup scripts");
    expect(summary.textContent).toContain("None in GOAT 2 (Dev)");
    expect(summary.textContent).toContain(
      "Secrets, provider logins, Pen state, threads, and worktrees were left untouched.",
    );
  });

  it("renders an inline error when import_from_dev fails", async () => {
    const { container, client } = await mountSection({
      status: { available: true, offerPrompt: false },
    });

    vi.spyOn(client, "command").mockResolvedValue({
      type: "command_result",
      reqId: "req-fail",
      ok: false,
      error: {
        code: "unavailable",
        reason: "internal",
        message: "Permission denied reading GOAT 2 (Dev) settings.",
        retryable: false,
      },
    });

    const buttonWrap = requireEl<HTMLElement>(container, "[data-dev-import-settings-button]");
    const button = requireEl<HTMLButtonElement>(buttonWrap, "button");
    await act(async () => {
      button.click();
    });
    await flushMacrotasks();

    const alert = requireEl<HTMLElement>(container, '[data-dev-import-settings] [role="alert"]');
    expect(alert.textContent).toContain("Permission denied reading GOAT 2 (Dev) settings.");
    expect(container.querySelector("[data-dev-import-summary]")).toBeNull();
  });
});
