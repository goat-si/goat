// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HostClient } from "../../host/client.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { OfflineTransport } from "../../host/transport.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { RoutinesSettingsMain, type RoutinesStorePort } from "../RoutinesSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let end = () => {};
beforeEach(() => setWebLocaleForTest("en"));
afterEach(() => { end(); setWebLocaleForTest(null); });

const flush = () => act(async () => { for (let turn = 0; turn < 8; turn += 1) await Promise.resolve(); });
const setNativeValue = (element: HTMLInputElement | HTMLTextAreaElement, value: string) => {
  const proto = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(proto, "value")!.set!.call(element, value);
  element.dispatchEvent(new Event("input", { bubbles: true }));
};
const findButton = (root: HTMLElement, label: string) => [...root.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === label);

it("opens a half-filled form again after the page was left, without its signing secret, until it is created or canceled", async () => {
  let fail = true;
  const created = vi.fn();
  const store: RoutinesStorePort = {
    listRoutines: async () => ({ ok: true, routines: [] }),
    createRoutine: async (input) => {
      if (fail) return { ok: false, message: "Host said no" };
      created(input);
      return { ok: true };
    },
    updateRoutine: async () => ({ ok: true }),
    setRoutineEnabled: async () => ({ ok: true }),
    runRoutineNow: async () => ({ ok: true }),
    deleteRoutine: async () => ({ ok: true }),
  };
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  end = (() => { act(() => root.unmount()); client.close(); container.remove(); });
  const show = async (open: boolean) => {
    await act(async () => root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{open ? <RoutinesSettingsMain store={store} /> : null}</HostProvider>,
    ));
    await flush();
  };
  const press = (label: string) => act(async () => findButton(container, label)?.click());
  const title = () => container.querySelector<HTMLInputElement>('input[name="routineTitle"]');
  const prompt = () => container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]');
  const secret = () => container.querySelector<HTMLInputElement>("input[type=password]");
  await show(true);
  await press("Create routine");
  await act(async () => { setNativeValue(title()!, "Review digest"); });
  await act(async () => { setNativeValue(prompt()!, "Summarize open reviews"); });
  await press("Webhook");
  await act(async () => { container.querySelector<HTMLButtonElement>('[data-webhook-preset="github"]')?.click(); });
  expect(secret()).not.toBeNull();
  await act(async () => { setNativeValue(secret()!, "whsec_never_kept"); });
  await show(false);
  expect(title()).toBeNull();
  await show(true);
  expect(title()?.value).toBe("Review digest");
  expect(prompt()?.value).toBe("Summarize open reviews");
  expect(secret()?.value).toBe("");

  await press("Interval");
  const submit = async () => { await act(async () => container.querySelector<HTMLButtonElement>('button[type="submit"]')?.click()); await flush(); };
  await submit();
  expect(title()?.value).toBe("Review digest");
  fail = false;
  await submit();
  expect(created).toHaveBeenCalledTimes(1);
  await show(false);
  await show(true);
  expect(title()).toBeNull();
  await press("Create routine");
  expect(title()?.value).toBe("");
  await act(async () => { setNativeValue(title()!, "Dropped"); });
  await press("Cancel");
  await press("Create routine");
  expect(title()?.value).toBe("");

  // A form that waits on an app event asks for the events again when it is back (here the host is out of reach).
  await press("App event");
  await flush();
  const answered = container.querySelector("form")!.textContent;
  await show(false);
  await show(true);
  expect(container.querySelector("form")!.textContent).toBe(answered);
});

it("keeps what was written after a routine was sent, and drops what was sent", async () => {
  const answers: Array<() => void> = [];
  const store = { listRoutines: async () => ({ ok: true, routines: [] }), createRoutine: () => new Promise((resolve) => answers.push(() => resolve({ ok: true }))) } as unknown as RoutinesStorePort;
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  end = () => { act(() => root.unmount()); client.close(); container.remove(); };
  const show = async (open: boolean) => {
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{open ? <RoutinesSettingsMain store={store} /> : null}</HostProvider>));
    await flush();
  };
  const title = () => container.querySelector<HTMLInputElement>('input[name="routineTitle"]');
  const send = async () => { await act(async () => container.querySelector<HTMLButtonElement>('button[type="submit"]')?.click()); await flush(); };
  const answer = async () => { await act(async () => answers.shift()!()); await flush(); };
  await show(true);
  await act(async () => findButton(container, "Create routine")?.click());
  await act(async () => { setNativeValue(title()!, "First"); });
  await act(async () => { setNativeValue(container.querySelector<HTMLTextAreaElement>('textarea[name="routinePrompt"]')!, "Do it"); });
  await send();
  await show(false);
  await show(true);
  await act(async () => { setNativeValue(title()!, "Second"); });
  await answer();
  expect(title()?.value).toBe("Second");
  await send();
  await show(false);
  await answer();
  await show(true);
  expect(title()).toBeNull();
  await act(async () => findButton(container, "Create routine")?.click());
  expect(title()?.value).toBe("");
});
