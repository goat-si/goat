// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ThreadId } from "@goat2/contracts";
import type { LiveViewControlState } from "@goat2/contracts-rs";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { reloadPersonHoldsForTests, usePersonHeldBrowserTabs } from "../browser/personHold.ts";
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
const RUNTIME = "runtime-tab";
const STUDIO = { nodeId: "studio", name: "Mac Studio" };
let unmount = () => {};
let steps: unknown[] = [];
let refusal: string | null = null;
let control: ((state: LiveViewControlState) => void) | null = null;

beforeEach(() => { steps = []; refusal = null; control = null; });
afterEach(() => {
  unmount();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  reloadPersonHoldsForTests();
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
    return refusal === null ? { ok: true } : { ok: false, error: { reason: "not_allowed", message: refusal } };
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
      <DockCaptchaCard threadId="t1" entry={entry} machine={machine} disabled={false} onTakeOver={async () => { steps.push("take over"); }} onResolve={async (outcome) => { steps.push(outcome); }} />
    </V1I18n></HostProvider>,
  ));
  return page;
}
const press = (name: "show" | "done" | "dismiss") => act(async () => document.querySelector<HTMLButtonElement>("[data-captcha-" + name + "]")!.click());
const panel = (threadId = "t1") => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)));

it("shows the agent's own tab without loading it again, and gives it back before Done", async () => {
  const hold = vi.fn(async (id: string, active: boolean) => { steps.push([id, active]); });
  (window as { goat2Desktop?: unknown }).goat2Desktop = { preview: { setExplicitHumanTakeover: hold } };
  openGoat2BrowserTab(ref, "tab-1", "https://shop.example.com/", RUNTIME);
  const before = readGoat2ThreadBrowser(ref);
  const page = await mount("tab-1");
  await press("show");
  expect([steps, panel().activeSurfaceId, readGoat2ThreadBrowser(ref) === before]).toEqual([["take over", [RUNTIME, true]], "browser:tab-1", true]);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers).toEqual({ [RUNTIME]: "t1" });
  steps = [];
  refusal = "The browser could not confirm that the CAPTCHA is gone.";
  await press("done");
  const done = { type: "resolve_request", threadId: "t1", requestId: "captcha_1", outcome: "accept" };
  expect([steps, page.querySelector('[role="alert"]')?.textContent]).toEqual([[[RUNTIME, false], done], "The CAPTCHA is still there. Solve it, then choose Done again."]);
  expect(usePersonHeldBrowserTabs.getState().explicitTakeovers).toEqual({});
  refusal = null;
  await press("done");
  expect(page.querySelector('[role="alert"]')).toBeNull();
  steps = [];
  await press("dismiss");
  expect(steps.at(-1)).toBe("cancel");
});

it("releases a tab of another machine that the person controls here", async () => {
  await mount("tab-1", STUDIO);
  await press("show");
  const key = Object.keys(useRightPanelStore.getState().byThreadKey)[0]!;
  expect(key).toContain("studio");
  const threadId = key.slice(key.indexOf(":") + 1);
  await act(async () => control!({ threadId, surface: "browser", tabId: "tab-1", controller: "you", canOperate: true, generation: 1 } as unknown as LiveViewControlState));
  steps = [];
  await press("done");
  expect(steps).toEqual([
    ["release", { threadId: "t1", surface: "browser", tabId: "tab-1", machine: STUDIO }],
    { type: "resolve_request", threadId: "t1", requestId: "captcha_1", outcome: "accept", machine: STUDIO },
  ]);
});

it("points to the person's own Chrome, and opens no empty tab for it or for a tab that is gone", async () => {
  (window as { goat2Desktop?: unknown }).goat2Desktop = { preview: {} };
  expect((await mount("chrome:profile:42")).textContent).toContain("open in your Chrome");
  expect(document.querySelector("[data-captcha-show]")).toBeNull();
  unmount();
  await mount("closed-tab");
  expect(document.querySelector("[data-captcha-show]")).toBeNull();
  await press("done");
  expect([steps.length, panel().surfaces]).toEqual([1, []]);
});
