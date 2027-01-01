// @vitest-environment jsdom
import { act } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { ProviderView, providerPort } from "./__tests__/providerFixtures.tsx";
import { ProviderWarning } from "./AsideAccountSwitch.tsx";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const view = new ProviderView();
afterEach(() => {
  view.cleanup();
  vi.restoreAllMocks();
  delete (window as { goat2Host?: unknown }).goat2Host;
});

const signedOut = (rest: string, account = "u0", checkedAt = "2027-01-01T00:00:00.000Z") => ({
  instanceId: "aside", driver: "aside", enabled: true, config: [], environment: [],
  setup: { canAuthenticate: false, canInstall: false },
  probe: { installed: true, status: "warning", auth: { status: "unknown" }, models: [], checkedAt, message: `This Aside account is signed out (${account})${rest}` },
}) as unknown as ServerProviderEntry;

it("takes the signed-in account with one click, and only when there is one", async () => {
  (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:4242/ws", token: "t" };
  const accounts = [
    { selector: "u0", label: "u0", active: true, hasSession: true },
    { selector: "u1", label: "Personal", active: false, hasSession: true },
    { selector: "u2", label: "Old", active: false, hasSession: false },
  ];
  const fetched = vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
    new Response(JSON.stringify({ diagnostics: { config: {}, accounts, hosts: [], profiles: [], folderGrants: [] } }), { status: 200 }));
  const call = vi.fn(async () => ({}));
  const shown = (e: ServerProviderEntry) => (
    <ProvidersProvider port={providerPort(call as unknown as HostProviderPort["call"])}><ProviderWarning e={e} /></ProvidersProvider>
  );
  const { container, render } = view.mount(shown(signedOut(". Models of connected providers still work.")));
  expect(fetched).not.toHaveBeenCalled();

  render(shown(signedOut(", but another account on this machine is signed in.")));
  await vi.waitFor(() => expect([...container.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Use Personal (u1)"]));
  await act(async () => { container.querySelector("button")!.click(); });
  expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", expect.objectContaining({ instanceId: "aside", config: { asideAccount: "u1" } }));

  // The next check found that account signed out too, and the first one signed in again.
  const before = fetched.mock.calls.length;
  render(shown(signedOut(", but another account on this machine is signed in.", "u1", "2027-01-01T00:05:00.000Z")));
  await vi.waitFor(() => expect([...container.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Use u0"]));
  expect(fetched.mock.calls.length).toBeGreaterThan(before);
});
