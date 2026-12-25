// @vitest-environment jsdom
// The two sign-in gates as the real App draws them: the hosted page's own sign-in, and the local account gate, which
// stays through its own steps (the confirmation after an invite code) although it no longer blocks the workspace.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { __resetCloudAccountStoreForTests } from "../auth/cloudAccountClient.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { __resetHostedAuthStoreForTests, startHostedProviderSignIn } from "../hosted/hostedAuth.ts";
import { __resetHostedWorkspaceStoreForTests } from "../hosted/hostedRuntime.ts";
import { DEFAULT_UI, UiStore } from "../ui-state/uiState.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
beforeEach(() => {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({ matches: false, media: query, onchange: null, addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {}, dispatchEvent: () => true }),
  });
});
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  __resetCloudAccountStoreForTests();
  vi.unstubAllEnvs();
  __resetHostedAuthStoreForTests();
  __resetHostedWorkspaceStoreForTests();
  history.replaceState(null, "", "/");
  sessionStorage.clear();
  localStorage.clear();
});

async function openApp(scene: string | null): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const host = new FakeHost(demoWorld());
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const store = new UiStore({ ...DEFAULT_UI, mode: "threads" }, null);
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.close(); container.remove(); });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}>
        <App ui={store} scene={scene} />
      </HostProvider>,
    );
  });
  return container;
}

const gate = () => document.querySelector<HTMLElement>("[data-cloud-auth-gate]");
const gateButton = (text: string) => [...(gate()?.querySelectorAll("button") ?? [])].find((button) => button.textContent?.trim() === text);

function accountHost(tier: "none" | "waitlist") {
  const signedIn = tier !== "none";
  const status = {
    authenticated: signedIn, authGateRequired: true, status: signedIn ? "signed_in" : "anonymous", loginUrl: "https://auth.trygoat.ai",
    providers: { google: "enabled", github: "disabled" },
    account: signedIn ? { accountId: "a", email: "a@example.com", displayName: "A", provider: "google" } : null,
    earlyAccess: signedIn ? { status: "waitlist", relayAllowed: false, tier: "waitlist" } : null,
  };
  const fetchImpl = vi.fn(async (url: string | URL | Request) => Response.json(
    String(url).endsWith("/api/account/status") ? status : { earlyAccess: { status: "earlyAccess", relayAllowed: true, tier: "pro", maxHosts: 15, maxPhones: 5 } },
  ));
  __resetCloudAccountStoreForTests({ config: { baseUrl: "http://127.0.0.1:4193", token: "tok" }, fetchImpl: fetchImpl as unknown as typeof fetch });
}

const workspace = () => document.querySelector<HTMLElement>("[data-shell-workspace]")!;

/** Opens the hosted page the way a finished provider sign-in returns to it; `answer` settles the session read. */
async function openReturningHostedPage() {
  vi.stubEnv("VITE_GOAT2_HOSTED", "1");
  const exchange = Promise.withResolvers<Response>();
  const fetchImpl = vi.fn(() => exchange.promise);
  __resetHostedAuthStoreForTests({ fetchImpl, navigate: () => {} });
  startHostedProviderSignIn("google");
  history.replaceState(null, "", "/#web_auth=g2w_signin_gate_code_123456");
  await openApp(null);
  await vi.waitFor(() => expect(gate()?.querySelector("[data-auth-gate-loading]")).toBeTruthy());
  expect(workspace().hasAttribute("inert")).toBe(true);
  await vi.waitFor(() => expect(fetchImpl).toHaveBeenCalledTimes(1));
  return { answer: (response: Response) => act(async () => { exchange.resolve(response); await exchange.promise; }) };
}

function expectHostedSignIn() {
  expect(gate()!.querySelector("[data-auth-gate-google]")).not.toBeNull();
  // The hosted page has no local host to go on with.
  expect(gateButton("Continue without signing in")).toBeUndefined();
  expect(workspace().hasAttribute("inert")).toBe(true);
}

it("shows the sign-in screen on the hosted page to a person who is signed out", async () => {
  vi.stubEnv("VITE_GOAT2_HOSTED", "1");
  await openApp(null);
  await vi.waitFor(() => expect(gate()).not.toBeNull());
  expectHostedSignIn();
});

it("opens the workspace on the hosted page once the session read answers signed in", async () => {
  const page = await openReturningHostedPage();
  const key = "A".repeat(43);
  await page.answer(Response.json({
    account: { accountId: "acct", email: "o@example.com", name: "O", tier: "pro", browserWorkspace: true, relayAllowed: true, maxHosts: 5 },
    entitlement: "e.y.s", entitlementExpiresAt: Date.UTC(2100, 0, 1), assertion: { body: "Ym9keQ", sig: "c2ln" },
    relayUrl: "https://relay.trygoat.ai", hosts: [{ nodeId: "a".repeat(26), name: "hub", noisePub: key, signPub: key, deviceKind: "host" }],
  }));
  await vi.waitFor(() => expect(gate()).toBeNull());
  expect(workspace().hasAttribute("inert")).toBe(false);
  expect(workspace().style.display).not.toBe("none");
});

it("shows the sign-in screen on the hosted page once the session read is refused", async () => {
  const page = await openReturningHostedPage();
  await page.answer(Response.json({ message: "This sign-in expired." }, { status: 401 }));
  await vi.waitFor(() => expect(gate()?.querySelector("[data-auth-gate-loading]")).toBeNull());
  expectHostedSignIn();
  expect(gate()!.textContent).toContain("This sign-in expired.");
});

it("shows the hosted sign-in scene", async () => {
  await openApp("hosted-qr");
  await vi.waitFor(() => expect(gate()).not.toBeNull());
  expect(workspace().hasAttribute("inert")).toBe(true);
});

it("shows the local account gate until the person goes on without signing in", async () => {
  accountHost("none");
  await openApp(null);
  await vi.waitFor(() => expect(gate()).not.toBeNull());
  await act(async () => { gateButton("Continue without signing in")!.click(); });
  expect(gate()).toBeNull();
});

it("keeps the local gate on its confirmation after an invite code, until Continue", async () => {
  accountHost("waitlist");
  await openApp(null);
  await vi.waitFor(() => expect(gate()?.querySelector("[data-auth-gate-invite-input]")).toBeTruthy());
  const input = gate()!.querySelector<HTMLInputElement>("[data-auth-gate-invite-input]")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "GOAT-ABCD-1234");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => { input.form!.requestSubmit(); });
  await vi.waitFor(() => expect(gate()?.querySelector("[data-auth-gate-continue]")).toBeTruthy());
  await act(async () => { gate()!.querySelector<HTMLButtonElement>("[data-auth-gate-continue]")!.click(); });
  expect(gate()).toBeNull();
});
