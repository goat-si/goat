// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-13T12:00:00.000Z");
const AT = "2026-12-13T11:55:00.000Z";

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    act(() => activeRoot!.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
  vi.restoreAllMocks();
});

function makePort(
  callImpl: (method: string, payload: unknown) => Promise<unknown> = async () => ({}),
): HostProviderPort {
  return {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function mountDetail(entry: ServerProviderEntry, port: HostProviderPort) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(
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
  return container;
}

function claudeBase(): ServerProviderEntry {
  return demoProviderEntries(AT).find((entry) => entry.instanceId === "claudeAgent")!;
}

describe("ProviderDetail remote & headless authentication UX", () => {
  it("renders manual callback paste box and relay status for terminal interactions with acceptsCallback=true", async () => {
    const calls: Array<{ method: string; payload: unknown }> = [];
    const port = makePort(async (method, payload) => {
      calls.push({ method, payload });
      return {};
    });

    const entry: ServerProviderEntry = {
      ...claudeBase(),
      probe: {
        ...claudeBase().probe,
        status: "warning",
        auth: { ...claudeBase().probe.auth, status: "unauthenticated" },
      },
      authFlow: {
        instanceId: "claudeAgent",
        phase: "waiting",
        flowId: "claude-flow-1",
        authorizationUrl:
          "https://claude.ai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcallback&state=abc",
        expiresAt: null,
        message: "Complete sign-in to continue.",
        loopbackRelay: "portBusy",
        methods: [
          { id: "claude-login", name: "Sign in with Claude", description: null, type: "terminal" },
          { id: "setup-token", name: "Use Claude setup token", description: null, type: "credentials" },
        ],
        interaction: {
          type: "terminal",
          id: "terminal",
          output: "Open your browser to continue",
          outputOffset: 29,
          acceptsCallback: true,
        },
      },
    };

    const container = mountDetail(entry, port);

    const statusCard = container.querySelector("[data-provider-remote-auth]");
    expect(statusCard).not.toBeNull();
    expect(statusCard?.getAttribute("data-loopback-relay")).toBe("portBusy");
    expect(statusCard?.textContent).toContain("callback port is busy");

    const callbackBox = container.querySelector("[data-provider-callback]");
    expect(callbackBox).not.toBeNull();
    const input = callbackBox!.querySelector<HTMLInputElement>("input");
    expect(input).not.toBeNull();

    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {
      setter.call(input, "http://localhost:1455/callback?code=ok&state=abc");
      input!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const finishBtn = callbackBox!.querySelector<HTMLButtonElement>('[data-provider-action="complete-sign-in"]')!;
    expect(finishBtn.disabled).toBe(false);
    await act(async () => {
      finishBtn.click();
    });

    expect(calls).toContainEqual({
      method: "providerAuth.complete",
      payload: {
        instanceId: "claudeAgent",
        flowId: "claude-flow-1",
        callbackUrl: "http://localhost:1455/callback?code=ok&state=abc",
      },
    });
  });

  it("never silently swallows browser-open failure and surfaces copy-link fallback alert", async () => {
    vi.spyOn(window, "open").mockReturnValue(null);
    const port = makePort();
    const entry: ServerProviderEntry = {
      ...claudeBase(),
      probe: {
        ...claudeBase().probe,
        status: "warning",
        auth: { ...claudeBase().probe.auth, status: "unauthenticated" },
      },
      authFlow: {
        instanceId: "claudeAgent",
        phase: "waiting",
        flowId: "codex-flow-2",
        authorizationUrl: "https://auth.openai.com/oauth/authorize?state=s1",
        expiresAt: null,
        message: "Finish signing in in your browser.",
        loopbackRelay: "active",
        interaction: {
          type: "browser",
          id: "codex-flow-2",
          url: "https://auth.openai.com/oauth/authorize?state=s1",
          requiresConsent: false,
          acceptsCallback: true,
        },
      },
    };

    const container = mountDetail(entry, port);
    const openBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Open browser"),
    )!;
    expect(openBtn).toBeTruthy();

    await act(async () => {
      openBtn.click();
    });

    const alert = container.querySelector('[data-browser-open-blocked]');
    expect(alert).not.toBeNull();
    expect(alert?.getAttribute("role")).toBe("alert");
    expect(alert?.textContent).toContain("Copy the sign-in link");
  });

  it("renders alternative sign-in method buttons when a sign-in flow fails", async () => {
    const calls: Array<{ method: string; payload: unknown }> = [];
    const port = makePort(async (method, payload) => {
      calls.push({ method, payload });
      return {};
    });

    const entry: ServerProviderEntry = {
      ...claudeBase(),
      probe: {
        ...claudeBase().probe,
        status: "warning",
        auth: { ...claudeBase().probe.auth, status: "unauthenticated" },
      },
      authFlow: {
        instanceId: "claudeAgent",
        phase: "failed",
        flowId: "claude-flow-failed",
        authorizationUrl: null,
        expiresAt: null,
        message: "macOS Keychain is locked on this host.",
        methods: [
          { id: "claude-login", name: "Sign in with Claude", description: null, type: "terminal" },
          { id: "setup-token", name: "Use Claude setup token", description: null, type: "credentials" },
          { id: "api-key", name: "Use Anthropic API key", description: null, type: "credentials" },
        ],
        interaction: null,
      },
    };

    const container = mountDetail(entry, port);
    const alt = container.querySelector("[data-failed-auth-alternatives]");
    expect(alt).not.toBeNull();
    const setupTokenBtn = Array.from(alt!.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Use Claude setup token"),
    )!;
    expect(setupTokenBtn).toBeTruthy();

    await act(async () => {
      setupTokenBtn.click();
    });

    expect(calls).toContainEqual({
      method: "providerAuth.start",
      payload: { instanceId: "claudeAgent", methodId: "setup-token" },
    });
  });

  it("exposes alternative sign-in methods from idle authFlow before/after default start fails (P1-AUTH-03)", async () => {
    const calls: Array<{ method: string; payload: unknown }> = [];
    const port = makePort(async (method, payload) => {
      calls.push({ method, payload });
      if (method === "providerAuth.start" && !(payload as { methodId?: string }).methodId) {
        throw new Error("Could not obtain the Cursor sign-in URL.");
      }
      return {};
    });

    const cursorEntry: ServerProviderEntry = {
      ...claudeBase(),
      instanceId: "cursor",
      driver: "cursor",
      probe: {
        ...claudeBase().probe,
        status: "warning",
        auth: { ...claudeBase().probe.auth, status: "unauthenticated" },
      },
      authFlow: {
        instanceId: "cursor",
        phase: "idle",
        flowId: null,
        authorizationUrl: null,
        expiresAt: null,
        message: null,
        methods: [
          { id: "browser", name: "Sign in with Cursor", description: null, type: "agent" },
          { id: "api-key", name: "Use Cursor API key", description: null, type: "credentials" },
        ],
        interaction: null,
      },
    };

    const container = mountDetail(cursorEntry, port);
    const alt = container.querySelector("[data-failed-auth-alternatives]");
    expect(alt).not.toBeNull();
    const apiKeyBtn = Array.from(alt!.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Use Cursor API key"),
    )!;
    expect(apiKeyBtn).toBeTruthy();

    await act(async () => {
      apiKeyBtn.click();
    });

    expect(calls).toContainEqual({
      method: "providerAuth.start",
      payload: { instanceId: "cursor", methodId: "api-key" },
    });
  });

  it("shows failure message and alternative methods when Change account fails asynchronously on an authenticated provider", () => {
    const port = makePort(async () => ({}));
    const cursorEntry: ServerProviderEntry = {
      ...claudeBase(),
      instanceId: "cursor",
      driver: "cursor",
      probe: {
        ...claudeBase().probe,
        status: "ready",
        auth: { ...claudeBase().probe.auth, status: "authenticated", email: "user@example.com" },
      },
      authFlow: {
        instanceId: "cursor",
        phase: "failed",
        flowId: "cursor-switch-failed",
        authorizationUrl: null,
        expiresAt: null,
        message: "Cursor exited without confirming authentication.",
        methods: [
          { id: "browser", name: "Sign in with Cursor", description: null, type: "agent" },
          { id: "api-key", name: "Use Cursor API key", description: null, type: "credentials" },
        ],
        interaction: null,
      },
    };
    const container = mountDetail(cursorEntry, port);
    expect(container.textContent).toContain("Cursor exited without confirming authentication.");
    expect(container.querySelector("[data-failed-auth-alternatives]")).not.toBeNull();
  });
});

describe("Copy sign-in link", () => {
  const setClipboard = (value: unknown) => Object.defineProperty(navigator, "clipboard", { value, configurable: true });
  afterEach(() => { vi.useRealTimers(); setClipboard(undefined); });
  const LINK = "https://auth.example.com/authorize?state=s1";
  const flow = (interaction: NonNullable<NonNullable<ServerProviderEntry["authFlow"]>["interaction"]>, authorizationUrl: string | null): ServerProviderEntry => ({
    ...claudeBase(),
    authFlow: { instanceId: "claudeAgent", phase: "waiting", flowId: "f1", authorizationUrl, expiresAt: null, message: "Finish signing in.", interaction },
  });
  const cases = [
    ["browser step", flow({ type: "browser", id: "f1", url: LINK, requiresConsent: false, acceptsCallback: false }, LINK)],
    ["device code step", flow({ type: "deviceCode", id: "f1", url: LINK, userCode: "ABCD-1234" }, null)],
    ["device code step next to another sign-in page", flow({ type: "deviceCode", id: "f1", url: LINK, userCode: "ABCD-1234" }, "https://auth.example.com/other")],
  ] as const;
  const button = (c: HTMLElement) => Array.from(c.querySelectorAll("button")).find((b) => b.textContent === "Copy sign-in link" || b.textContent === "Copied")!;
  const press = async (c: HTMLElement) => { await act(async () => { button(c).click(); }); };
  const alert = (c: HTMLElement) => Array.from(c.querySelectorAll('[role="alert"]')).find((el) => el.textContent?.startsWith("Could not copy"));

  it.each(cases)("says so without a clipboard or when it refuses, next to the printed link: %s", async (_name, entry) => {
    setClipboard(undefined);
    const container = mountDetail(entry, makePort());
    await press(container);
    expect(button(container).textContent).toBe("Copy sign-in link");
    expect(alert(container)?.textContent).toBe("Could not copy. Select the text and copy it manually.");
    expect(container.querySelector("code")?.textContent).toBe(LINK);
    const writeText = vi.fn().mockRejectedValueOnce(new Error("denied")).mockResolvedValueOnce(undefined);
    setClipboard({ writeText });
    await press(container);
    expect(alert(container)).toBeDefined();
    await press(container);
    expect(writeText).toHaveBeenLastCalledWith(LINK);
    expect(button(container).textContent).toBe("Copied");
    expect(alert(container)).toBeUndefined();
  });

  it("goes back from Copied, and leaves no timer when the page closes", async () => {
    vi.useFakeTimers();
    setClipboard({ writeText: async () => {} });
    const container = mountDetail(cases[0][1], makePort());
    const idle = vi.getTimerCount();
    await press(container);
    expect(button(container).textContent).toBe("Copied");
    act(() => { vi.advanceTimersByTime(2_000); });
    expect(button(container).textContent).toBe("Copy sign-in link");
    await press(container);
    expect(vi.getTimerCount()).toBe(idle + 1);
    act(() => activeRoot!.unmount());
    activeRoot = null;
    expect(vi.getTimerCount()).toBeLessThanOrEqual(idle);
  });
});
