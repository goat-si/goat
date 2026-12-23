// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../i18n/groups/settings.ts";
import { CertTrustSettingsCard } from "./CertTrustSettingsCard.tsx";
import { SETTINGS_SECURITY_SYSTEM_PATH } from "./SettingsMode.tsx";
import { SettingsNav } from "./SettingsNav.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

interface Entry {
  readonly partition: string;
  readonly origin: string;
  readonly fingerprint: string;
  readonly error: string;
}

const entry = (port: number): Entry => ({
  partition: "persist:goat2-browser",
  origin: "https://localhost:" + port,
  fingerprint: "sha256/ABC" + port,
  error: "net::ERR_CERT_AUTHORITY_INVALID",
});

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function mount(onReturn?: () => void) {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  const render = (withCard: boolean) =>
    act(() => {
      root!.render(
        createElement(
          "div",
          null,
          onReturn
            ? createElement(SettingsNav, {
                path: SETTINGS_SECURITY_SYSTEM_PATH,
                onOpen: () => {},
                returnControl: { label: "Back", onReturn },
              })
            : null,
          withCard ? createElement(CertTrustSettingsCard) : null,
        ),
      );
    });
  // The nav is on screen, with its Escape listener, before the card is.
  if (onReturn) render(false);
  render(true);
}

async function settle() {
  await act(async () => {
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
  });
}

function installBridge(initial: Entry[]) {
  let entries = initial;
  const list = vi.fn(async () => entries);
  const revoke = vi.fn(async (target: { readonly origin: string }) => {
    entries = entries.filter((item) => item.origin !== target.origin);
    return true;
  });
  const revokeAll = vi.fn(async () => {
    const count = entries.length;
    entries = [];
    return count;
  });
  (window as unknown as Record<string, unknown>).goat2Desktop = { preview: { certTrust: { list, revoke, revokeAll } } };
  return { list, revoke, revokeAll };
}

/** Mounts the card and reads the list again: the store outlives one test. */
async function open(entries: Entry[], onReturn?: () => void) {
  const bridge = installBridge(entries);
  mount(onReturn);
  await settle();
  click(button("Refresh"));
  await settle();
  return bridge;
}

const button = (label: string, within: Element | null = container) =>
  [...(within?.querySelectorAll("button") ?? [])].find((b) => b.textContent === label) ?? null;
const row = (port: number) => container?.querySelector('[data-cert-trust-row="https://localhost:' + port + '"]') ?? null;
const bar = () => container?.querySelector<HTMLElement>("[data-inline-confirm]") ?? null;
const accept = () => bar()?.querySelector<HTMLButtonElement>("[data-inline-confirm-accept]") ?? null;

function click(target: HTMLElement | null) {
  expect(target).not.toBeNull();
  act(() => target?.click());
}

function pressEscape(target: EventTarget | null = document.activeElement) {
  const event = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  act(() => {
    target?.dispatchEvent(event);
  });
  return event;
}

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  container?.remove();
  container = null;
  delete (window as unknown as Record<string, unknown>).goat2Desktop;
});

describe("CertTrustSettingsCard", () => {
  it("renders nothing when the desktop certTrust bridge is unavailable", () => {
    mount();
    expect(container?.querySelector("[data-cert-trust-settings]")).toBeNull();
  });

  it("revokes one certificate only after the inline confirmation", async () => {
    const { revoke } = await open([entry(5173), entry(3000)]);
    click(button("Revoke", row(5173)));
    expect(revoke).not.toHaveBeenCalled();
    expect(row(5173)?.contains(bar())).toBe(true);
    expect(bar()?.textContent).toContain("https://localhost:5173");
    expect(bar()?.textContent).toContain("ask for your approval again");
    // Neutral box and Cancel, danger only on the button that acts, and the safe choice has the focus.
    const cancel = bar()?.querySelector<HTMLElement>("[data-inline-confirm-cancel]");
    expect(document.activeElement).toBe(cancel);
    expect(bar()?.getAttribute("style")).not.toContain("danger");
    expect(cancel?.getAttribute("style")).not.toContain("danger");
    expect(accept()?.getAttribute("style")).toContain("danger");

    click(accept());
    await settle();
    expect(revoke).toHaveBeenCalledTimes(1);
    expect(revoke).toHaveBeenCalledWith({
      partition: "persist:goat2-browser",
      origin: "https://localhost:5173",
      fingerprint: "sha256/ABC5173",
    });
    expect(row(5173)).toBeNull();
    expect(row(3000)).not.toBeNull();
    expect(bar()).toBeNull();
    expect(document.activeElement?.textContent).toBe("Trusted local HTTPS certificates");
  });

  it("revokes every certificate only after the inline confirmation", async () => {
    const { revokeAll } = await open([entry(5173), entry(3000)]);
    click(button("Revoke all"));
    expect(revokeAll).not.toHaveBeenCalled();
    expect(bar()?.textContent).toContain("Local HTTPS pages you approved before will ask for your approval again.");
    click(accept());
    await settle();
    expect(revokeAll).toHaveBeenCalledTimes(1);
    expect(container?.querySelector("[data-cert-trust-empty]")).not.toBeNull();
    expect(bar()).toBeNull();
  });

  it("keeps the certificates on Cancel, shows one bar at a time and gives the trigger its focus back", async () => {
    const { revoke, revokeAll } = await open([entry(5173)]);
    click(button("Revoke all"));
    click(button("Revoke", row(5173)));
    expect(container?.querySelectorAll("[data-inline-confirm]")).toHaveLength(1);
    expect(row(5173)?.contains(bar())).toBe(true);
    click(button("Cancel", bar()));
    expect(bar()).toBeNull();
    expect(document.activeElement).toBe(button("Revoke", row(5173)));
    expect(revoke).not.toHaveBeenCalled();
    expect(revokeAll).not.toHaveBeenCalled();
    expect(row(5173)).not.toBeNull();
  });

  it("answers Escape before the settings nav leaves Settings, wherever the focus is", async () => {
    const onReturn = vi.fn();
    const { revoke } = await open([entry(5173)], onReturn);
    for (const from of ["cancel", "body"]) {
      click(button("Revoke", row(5173)));
      if (from === "body") act(() => (document.activeElement as HTMLElement).blur());
      expect(pressEscape(from === "body" ? document.body : document.activeElement).defaultPrevented).toBe(true);
      expect(bar()).toBeNull();
      expect(onReturn).not.toHaveBeenCalled();
    }
    // With no bar open, Escape belongs to the nav again.
    pressEscape(document.body);
    expect(onReturn).toHaveBeenCalledTimes(1);
    expect(revoke).not.toHaveBeenCalled();
  });

  it("holds the bar, Escape and a second click while a revoke runs", async () => {
    const onReturn = vi.fn();
    const bridge = await open([entry(5173), entry(3000)], onReturn);
    let finish: (value: boolean) => void = () => {};
    bridge.revoke.mockImplementationOnce(() => new Promise<boolean>((resolve) => { finish = resolve; }));
    click(button("Revoke", row(5173)));
    click(accept());
    click(accept());
    pressEscape();
    expect(bridge.revoke).toHaveBeenCalledTimes(1);
    expect(bar()).not.toBeNull();
    expect(onReturn).not.toHaveBeenCalled();
    expect(button("Revoke", row(3000))?.disabled).toBe(true);
    finish(true);
    await settle();
  });

  it("keeps the bar open with the reason when a revoke throws or the certificate is still there", async () => {
    const bridge = await open([entry(5173)]);
    bridge.revoke.mockRejectedValueOnce(new Error("keychain locked"));
    click(button("Revoke", row(5173)));
    click(accept());
    await settle();
    expect(bar()?.querySelector('[role="alert"]')?.textContent).toBe("keychain locked");
    expect(container?.querySelectorAll('[role="alert"]')).toHaveLength(1);

    bridge.revoke.mockResolvedValueOnce(false);
    click(accept());
    await settle();
    expect(bar()?.querySelector('[role="alert"]')?.textContent).toBe("Could not revoke trust. Try again.");
    expect(row(5173)).not.toBeNull();
  });
});
