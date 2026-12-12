// Real Chromium verification of remote & headless provider sign-in layout (remote target banner,
// loopback relay status card, copyable auth URL, manual callback URL paste, and failed-auth method
// alternatives) across light and dark themes.
import "../app.css";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-13T12:00:00.000Z");
const AT = "2026-12-13T11:55:00.000Z";

let root: Root | null = null;
let host: HTMLDivElement | null = null;

afterEach(() => {
  if (root) act(() => root!.unmount());
  host?.remove();
  root = null;
  host = null;
  document.documentElement.classList.remove("dark");
  document.documentElement.style.colorScheme = "";
  setWebLocaleForTest(null);
});

it("renders remote loopback relay status and manual callback paste cleanly in Chromium without overflow", async () => {
  await page.viewport(840, 920);
  act(() => setWebLocaleForTest("en"));
  const calls: Array<{ method: string; payload: unknown }> = [];
  const port = {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn(async (method: string, payload: unknown) => {
      calls.push({ method, payload });
      return {};
    }),
  } as unknown as HostProviderPort;

  const base = demoProviderEntries(AT).find((e) => e.instanceId === "claudeAgent")!;
  const entry: ServerProviderEntry = {
    ...base,
    probe: {
      ...base.probe,
      status: "warning",
      auth: { ...base.probe.auth, status: "unauthenticated" },
    },
    authFlow: {
      instanceId: "claudeAgent",
      phase: "waiting",
      flowId: "claude-remote-flow",
      authorizationUrl:
        "https://claude.ai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcallback&state=nonce-1",
      expiresAt: "2026-12-13T12:05:00.000Z",
      message: "Complete sign-in to continue.",
      loopbackRelay: "portBusy",
      methods: [
        { id: "claude-login", name: "Sign in with Claude", description: null, type: "terminal" },
        { id: "setup-token", name: "Use Claude setup token", description: null, type: "credentials" },
        { id: "api-key", name: "Use Anthropic API key", description: null, type: "credentials" },
      ],
      interaction: {
        type: "terminal",
        id: "terminal",
        output: "Waiting for browser authorization…",
        outputOffset: 34,
        acceptsCallback: true,
      },
    },
  };

  for (const theme of ["light", "dark"] as const) {
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    document.documentElement.style.background = "var(--goat2-canvas)";
    document.body.style.margin = "0";
    document.body.style.background = "var(--goat2-canvas)";
    host = document.createElement("div");
    host.style.cssText =
      "width:760px;padding:24px;box-sizing:border-box;background:var(--goat2-canvas);color:var(--goat2-ink)";
    document.body.appendChild(host);
    const r = createRoot(host);
    root = r;
    act(() => {
      r.render(
        <ProvidersProvider port={port}>
          <ProviderDetail
            entry={entry}
            now={NOW}
            onKeptOff={() => {}}
            onRemoved={() => {}}
            onSelect={() => {}}
          />
        </ProvidersProvider>,
      );
    });

    const card = host.querySelector<HTMLElement>("[data-provider-remote-auth]");
    const callbackBox = host.querySelector<HTMLElement>("[data-provider-callback]");
    expect(card).not.toBeNull();
    expect(callbackBox).not.toBeNull();
    expect(card!.textContent).toContain("callback port is busy");
    expect(card!.getBoundingClientRect().height).toBeGreaterThan(20);
    expect(callbackBox!.getBoundingClientRect().height).toBeGreaterThan(20);
    expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth + 2);
    const fullHeight = Math.ceil(host.getBoundingClientRect().height) + 16;
    await page.viewport(800, Math.min(1600, Math.max(760, fullHeight)));
    await page.screenshot({
      element: host,
      path: `../../../../.vitest/remote-provider-auth-${theme}.png`,
    });

    act(() => r.unmount());
    host.remove();
    root = null;
    host = null;
  }
});
