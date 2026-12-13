// Chromium browser proof of First-Run 3-Provider CLI 1-Click Setup Card (Light & Dark).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort, PortProviderState } from "../providers/hostProviderPort.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { WelcomeProviders } from "./WelcomeProviders.tsx";
import { WelcomeShell } from "./WelcomeShell.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-14T01:00:00Z";

function makeFixtureEntries(): ServerProviderEntry[] {
  return [
    {
      instanceId: "claudeAgent",
      driver: "claudeAgent",
      enabled: true,
      capabilities: {},
      setup: { canInstall: true, canAuthenticate: true },
      probe: {
        installed: true,
        version: "2.1.12",
        cli: "present",
        status: "ready",
        auth: { status: "authenticated", label: "Max" },
        models: [{ slug: "claude-sonnet-4-6", displayName: "Claude Sonnet 4.6" }],
        checkedAt: AT,
      },
    } as unknown as ServerProviderEntry,
    {
      instanceId: "codex",
      driver: "codex",
      enabled: true,
      capabilities: {},
      setup: { canInstall: true, canAuthenticate: true },
      install: {
        driver: "codex",
        operationId: "op-codex-1",
        phase: "downloading",
        downloadedBytes: 42,
        totalBytes: 100,
        version: "0.52.0",
        installedVersion: null,
        canRemove: false,
        message: null,
      },
      probe: {
        installed: false,
        cli: "missing",
        status: "error",
        auth: { status: "unknown" },
        models: [],
        checkedAt: AT,
      },
    } as unknown as ServerProviderEntry,
    {
      instanceId: "antigravity",
      driver: "antigravity",
      enabled: true,
      capabilities: {},
      setup: { canInstall: true, canAuthenticate: true },
      install: {
        driver: "antigravity",
        operationId: "op-agy-2",
        phase: "failed",
        downloadedBytes: 0,
        totalBytes: null,
        version: null,
        installedVersion: null,
        canRemove: false,
        message: "Installer script timed out while reaching antigravity.google.",
      },
      probe: {
        installed: false,
        status: "error",
        auth: { status: "unknown" },
        models: [],
        checkedAt: AT,
      },
    } as unknown as ServerProviderEntry,
  ];
}

function makeFakePort(entries: ServerProviderEntry[], callSpy: ReturnType<typeof vi.fn>): HostProviderPort {
  const feed = { status: "live", refusal: null, providerHandoff: true } as unknown as PortProviderState;
  return {
    subscribe(listener: (list: readonly ServerProviderEntry[]) => void) {
      listener(entries);
      return () => {};
    },
    onRefused() {
      return () => {};
    },
    watchState(listener: (state: PortProviderState) => void) {
      listener(feed);
      return () => {};
    },
    call: callSpy,
  } as unknown as HostProviderPort;
}

let root: Root | null = null;
let host: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.removeAttribute("data-reduced-motion");
});

for (const theme of ["light", "dark"] as const) {
  it(`renders 3-Provider CLI 1-Click Setup Card in WelcomeShell (${theme})`, async () => {
    await page.viewport(960, 780);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.setAttribute("data-theme", theme);

    const callSpy = vi.fn().mockResolvedValue({ operationId: "op-retry-1" });
    const entries = makeFixtureEntries();
    const port = makeFakePort(entries, callSpy);
    const client = new HostClient(new FakeHost(demoWorld(), { connect: "open" }), {
      outbox: memoryStorage(),
      cache: null,
      demo: null,
    });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));

    host = document.createElement("div");
    host.style.cssText = "width:920px;min-height:680px;padding:16px;box-sizing:border-box;background:var(--goat2-backdrop)";
    document.body.append(host);
    root = createRoot(host);

    await act(async () => {
      root!.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(AT), desktop: false, build: null },
          children: createElement(ProvidersProvider, {
            port,
            children: createElement(WelcomeShell, {
              onClose: vi.fn(),
              machineName: "juns-studio",
              stage: 3,
              children: createElement(WelcomeProviders, { onContinue: vi.fn(), onBack: vi.fn() }),
            }),
          }),
        }),
      );
    });

    const shell = host.querySelector<HTMLElement>(".welcome-shell")!;
    expect(shell).not.toBeNull();
    expect(shell.textContent).toContain("1 of 3 CLIs detected");
    expect(shell.querySelector('[data-detection-badge="installed"]')?.textContent).toContain("v2.1.12");
    expect(shell.querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow")).toBe("42");
    expect(shell.querySelector('[data-welcome-install-error="antigravity"]')?.textContent).toContain("antigravity.google");

    // Verify no horizontal overflow inside the shell content column
    const content = shell.querySelector<HTMLElement>(".welcome-content")!;
    expect(content.scrollWidth).toBeLessThanOrEqual(content.clientWidth + 1);

    await page.screenshot({
      element: shell,
      path: `../../../../.vitest/read-aloud-cli-wizard/cli-wizard-${theme}.png`,
    });

    // Click Retry on Antigravity -> invokes real providerInstall.start RPC
    const agyRow = shell.querySelector<HTMLElement>('[data-welcome-provider-driver="antigravity"]')!;
    const retryBtn = [...agyRow.querySelectorAll("button")].find((b) => b.textContent === "Retry")!;
    await act(async () => {
      retryBtn.click();
    });
    expect(callSpy).toHaveBeenCalledWith("providerInstall.start", { instanceId: "antigravity" });
  });
}
