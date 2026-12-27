// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import "../../i18n/groups/settings.ts";
import { V1I18n } from "../../i18n.tsx";
import { VaultFenceCard } from "./VaultFenceCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let unmount: (() => void) | null = null;
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
});
afterEach(() => {
  unmount?.();
  unmount = null;
  document.body.innerHTML = "";
  vi.useRealTimers();
});

const flush = () => vi.advanceTimersByTimeAsync(5);

async function mount(served: boolean) {
  const fake = new FakeHost(demoWorld(), { now: () => "2026-12-25T00:00:00Z" });
  const message = "The Vault fence is for sessions with full access.";
  if (served) fake.serveVaultFence({ enforced: 2, notEnforced: [{ threadId: "t1", title: "Docs", message }] });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => act(() => root.unmount());
  await act(async () => {
    root.render(
      <HostProvider value={{ client, rawTransport: fake, now: () => new Date(0), desktop: true, build: null }}>
        <V1I18n>
          <VaultFenceCard />
        </V1I18n>
      </HostProvider>,
    );
    await flush();
  });
  const sent = () => fake.received.filter((frame) => frame.type === "update_settings" && "vaultFenceEnabled" in frame);
  return { fake, sent };
}

const card = () => document.querySelector("[data-vault-fence]");
const toggle = () => document.querySelector<HTMLButtonElement>("[data-vault-fence] [role=switch]");
const press = () =>
  act(async () => {
    toggle()?.click();
    await flush();
  });

describe("the switch of the Vault fence", () => {
  it("is not there on a host that cannot turn the fence on", async () => {
    await mount(false);
    expect(card()).toBeNull();
  });

  it("is off until a person turns it on, and then says which sessions run without the fence", async () => {
    const { sent } = await mount(true);
    expect(toggle()?.getAttribute("aria-checked")).toBe("false");
    expect(document.querySelector("[data-vault-fence-count]")).toBeNull();
    // What it does not do is said before anybody uses it, and not in the part that is folded away.
    const limit = document.querySelector("[data-vault-fence-limit]");
    expect(limit?.textContent).toContain("Claude on macOS");
    expect(limit?.closest("details")).toBeNull();
    await press();
    expect(sent()).toMatchObject([{ vaultFenceEnabled: true }]);
    expect(toggle()?.getAttribute("aria-checked")).toBe("true");
    expect(document.querySelector("[data-vault-fence-count]")?.textContent).toContain("2");
    const gaps = document.querySelector("[data-vault-fence-gaps]")?.textContent;
    expect(gaps).toContain("Docs");
    expect(gaps).toContain("The Vault fence is for sessions with full access.");
    await press();
    expect(sent()).toHaveLength(2);
    expect(document.querySelector("[data-vault-fence-gaps]")).toBeNull();
  });

  it("goes back and says why when the host refuses, as it does for a browser elsewhere", async () => {
    const { fake } = await mount(true);
    const refused = "the Vault fence can only be turned on or off in GOAT on this computer or on your own phone";
    fake.refuseVaultFence = refused;
    await press();
    expect(toggle()?.getAttribute("aria-checked")).toBe("false");
    expect(document.querySelector("[role=alert]")?.textContent).toContain("on this computer");
  });
});
