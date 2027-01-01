// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import type { LiveViewControlState } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { V1I18n } from "../i18n.tsx";
import { openGoat2BrowserTab, readGoat2ThreadBrowser } from "../previewStateStore.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { DockCaptchaCard } from "./DockCaptchaCard.tsx";
import type { Goat2DockHandoffEntry } from "./requests.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t1"));
/** As the desktop app names its tabs to the host. */
const HOST_TAB = JSON.stringify(["env", "t1", null, "tab-1"]);
const STUDIO = { nodeId: "studio", name: "Mac Studio" };
let unmount = () => {};
let steps: unknown[] = [];
let refusals: string[] = [];
let control: ((state: LiveViewControlState) => void) | null = null;

beforeEach(() => { steps = []; refusals = []; control = null; });
afterEach(() => {
  unmount();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.useRealTimers();
  useRightPanelStore.setState({ byThreadKey: {} });
});

const client = () => ({
  getSnapshot: () => ({ connection: "open", state: { cards: {}, threads: {} } }),
  subscribe: () => () => {},
  setDocumentHidden: () => {},
  watchHostStatus: () => () => {},
  subscribeLiveViewControl: (listener: (state: LiveViewControlState) => void) => { control = listener; return () => {}; },
  liveViewReleaseControl: async (target: unknown) => { steps.push(["release", target]); return { ok: true }; },
  command: async (body: { outcome: string }) => {
    steps.push(body);
    const message = refusals.shift();
    return message === undefined ? { ok: true } : { ok: false, error: { reason: "not_allowed", message } };
  },
}) as unknown as HostClient;

async function mount(tabId: string, machine?: typeof STUDIO) {
  const entry = {
    request: { requestId: "captcha_1", kind: "handoff", summary: "", at: "2026-12-31T00:00:00.000Z" },
    handoff: { target: { kind: "browser", tabId }, title: "Complete the CAPTCHA in this browser tab", location: "The agent's browser tab", need: "captcha" },
  } as unknown as Goat2DockHandoffEntry;
  const page = document.body.appendChild(document.createElement("div"));
  const root = createRoot(page);
  unmount = () => { act(() => root.unmount()); page.remove(); };
  await act(async () => root.render(
    <HostProvider value={{ client: client(), now: () => new Date(0), desktop: false, build: null }} offline={null}><V1I18n>
      <DockCaptchaCard threadId="t1" entry={entry} machine={machine} disabled={false} onResolve={async (outcome) => { steps.push(outcome); }} />
    </V1I18n></HostProvider>,
  ));
  return page;
}
const press = (name: "show" | "done" | "dismiss") => act(async () => document.querySelector<HTMLButtonElement>("[data-captcha-" + name + "]")!.click());
const panel = (threadId = "t1") => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)));

const DONE = { type: "resolve_request", threadId: "t1", requestId: "captcha_1", outcome: "accept" };
const alert = () => document.querySelector('[role="alert"]')?.textContent;

it("shows the agent's own tab without loading it again, and says why Done was refused", async () => {
  const hold = vi.fn();
  (window as { goat2Desktop?: unknown }).goat2Desktop = { preview: { setExplicitHumanTakeover: hold } };
  openGoat2BrowserTab(ref, "tab-1", "https://shop.example.com/");
  const before = readGoat2ThreadBrowser(ref);
  await mount(HOST_TAB);
  await press("show");
  // A lasting hold would keep the host from ever taking Done.
  expect([panel().activeSurfaceId, readGoat2ThreadBrowser(ref) === before, hold.mock.calls, steps]).toEqual(["browser:tab-1", true, [], []]);
  refusals = ["The browser could not confirm that the CAPTCHA is gone."];
  await press("done");
  expect([steps, alert()]).toEqual([[DONE], "The CAPTCHA seems to be there still. Solve it, then choose Done again."]);
  await press("done");
  await press("done");
  expect([steps, alert()]).toEqual([[DONE, DONE], undefined]);
});

it("waits while the tab still counts as in use, and not for ever", async () => {
  vi.useFakeTimers();
  const inUse = "Release control of this tab before choosing Done.";
  await mount(HOST_TAB);
  refusals = [inUse, inUse];
  await press("done");
  expect(document.querySelector('[role="status"]')?.textContent).toBe("Checking the page…");
  await act(() => vi.advanceTimersByTimeAsync(2000));
  expect([steps.length, alert()]).toEqual([3, undefined]);
  unmount();
  steps = [];
  await mount(HOST_TAB);
  refusals = Array(9).fill(inUse);
  await press("done");
  await act(() => vi.advanceTimersByTimeAsync(20_000));
  expect([steps.length, alert()]).toEqual([5, "The tab is still in use. Release control of it, then choose Done again."]);
});

it("shows a picture by the host's whole tab id, and releases it before Done and Dismiss", async () => {
  await mount(HOST_TAB);
  await press("show");
  expect(panel().activeSurfaceId).toBe("browser:" + HOST_TAB);
  await act(async () => control!({ threadId: "t1", surface: "browser", tabId: HOST_TAB, controller: "you", canOperate: true, generation: 1 } as unknown as LiveViewControlState));
  const release = ["release", { threadId: "t1", surface: "browser", tabId: HOST_TAB }];
  await press("dismiss");
  await press("done");
  expect(steps).toEqual([release, "cancel", release, DONE]);
});

it("opens nothing for a tab it cannot show, and says where to go", async () => {
  (window as { goat2Desktop?: unknown }).goat2Desktop = { preview: {} };
  for (const [tabId, machine, said, canFinish] of [
    ["chrome:profile:42", undefined, "open in your Chrome", true],
    ["closed-tab", undefined, "this window cannot show", true],
    [HOST_TAB, STUDIO, "on Mac Studio", false],
  ] as const) {
    expect((await mount(tabId, machine)).textContent).toContain(said);
    expect([document.querySelector("[data-captcha-show]"), document.querySelector("[data-captcha-done]") !== null]).toEqual([null, canFinish]);
    unmount();
  }
});
