// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { Goat2LoginOffer, Goat2LoginOffersBridge } from "../components/preview/previewBridge";
import { BrowserSaveLoginBar } from "./BrowserSaveLoginBar.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup = () => {};
afterEach(() => cleanup());

const OFFER: Goat2LoginOffer = { offerId: "o1", tabId: "tab", origin: "https://login.example.com:8443", username: "ann", update: false, state: "offered" };

async function mount(offer: Goat2LoginOffer, over: Partial<Goat2LoginOffersBridge> = {}, tabId: string | null = "tab") {
  let emit: Parameters<Goat2LoginOffersBridge["onEvent"]>[0] = () => {};
  const off = vi.fn();
  const bridge = {
    list: vi.fn(async () => [offer]), respond: vi.fn(async () => "created"), unlock: vi.fn(async () => "unlocked" as const), copyPassword: vi.fn(async () => true),
    onEvent: vi.fn((listener: typeof emit) => { emit = listener; return off; }), ...over,
  };
  const container = document.body.appendChild(document.createElement("div"));
  const root = createRoot(container);
  cleanup = () => { act(() => root.unmount()); container.remove(); cleanup = () => {}; };
  await act(async () => root.render(<BrowserSaveLoginBar tabId={tabId} bridge={bridge} />));
  const input = () => container.querySelector("input")!;
  return {
    container, bridge, off, input,
    send: (event: Parameters<typeof emit>[0]) => act(async () => emit(event)),
    click: (selector: string) => act(async () => container.querySelector<HTMLButtonElement>(selector)!.click()),
    type: (value: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(), value);
      input().dispatchEvent(new Event("input", { bubbles: true }));
    }),
  };
}

it("shows one tab its own offer with the whole site, takes no focus, saves the edited name and goes when main settles it", async () => {
  const h = await mount(OFFER);
  expect(h.container.textContent).toContain("login.example.com:8443");
  expect([h.input().value, document.activeElement]).toEqual(["ann", document.body]);
  await h.type("ann@example.com");
  await h.click("[data-save-login-submit]");
  expect(h.bridge.respond).toHaveBeenCalledWith("o1", { action: "save", username: "ann@example.com", updateShownFor: null });
  await h.send({ type: "settled", offerId: "o1" });
  expect(h.container.childElementCount).toBe(0);
  cleanup();
  expect(h.off).toHaveBeenCalledOnce();
  expect((await mount(OFFER, {}, "another tab")).container.childElementCount).toBe(0);
});

it("asks for an update by name, and agrees to it only for the name it showed", async () => {
  const h = await mount({ ...OFFER, update: true });
  const submit = () => h.container.querySelector("[data-save-login-submit]")!.textContent;
  expect(submit()).toBe("Update");
  await h.type("bob");
  expect(submit()).toBe("Save");
  await h.click("[data-save-login-submit]");
  await h.type("ann");
  await h.click("[data-save-login-submit]");
  expect(vi.mocked(h.bridge.respond).mock.calls.map(([, response]) => response)).toEqual([
    { action: "save", username: "bob", updateShownFor: null }, { action: "save", username: "ann", updateShownFor: "ann" },
  ]);
});

it("unlocks a locked Vault and says what went wrong", async () => {
  const h = await mount({ ...OFFER, state: "locked" }, { respond: vi.fn(async () => "locked"), unlock: vi.fn(async () => "locked" as const), copyPassword: vi.fn(async () => false) });
  const status = () => h.container.querySelector("[role=status]")!.textContent;
  expect(status()).toBe("The Vault is locked.");
  await h.click("[data-save-login-submit]");
  expect(h.bridge.unlock).toHaveBeenCalledWith("save a login to the Vault");
  expect(status()).toContain("still locked");
  await h.click('[aria-label="Copy password"]');
  expect(status()).toBe("The password was not copied.");
  await h.send({ type: "offer", offer: { ...OFFER, state: "saving" } });
  expect([...h.container.querySelectorAll("button")].every((button) => button.disabled)).toBe(true);
});

it("keeps an offer that was open before the window listened when another tab's event comes first", async () => {
  let answer = (_open: Goat2LoginOffer[]) => {};
  const h = await mount(OFFER, { list: () => new Promise((resolve) => { answer = resolve; }) });
  await h.send({ type: "offer", offer: { ...OFFER, offerId: "o2", tabId: "another tab" } });
  await act(async () => answer([OFFER]));
  expect(h.input().value).toBe("ann");
});

it("puts an offer away on Escape inside the bar, unless the key ends a composition", async () => {
  const h = await mount(OFFER);
  const escape = (init: KeyboardEventInit) => act(async () => { h.input().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, ...init })); });
  await escape({ isComposing: true });
  expect(h.bridge.respond).not.toHaveBeenCalled();
  await escape({});
  expect(h.bridge.respond).toHaveBeenCalledWith("o1", { action: "dismiss" });
});
