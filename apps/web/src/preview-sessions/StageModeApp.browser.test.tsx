// Stage Mode in the whole app (Part 15 P15-4), Chromium with the fake host: the thread header's stage toggle opens the
// 38 / 62 stage beside the real transcript; the browser tab's live frame and the agent's acting cursor draw the Glow
// HUD; the phone tab shows the person's simulator with its owner badge. Light and dark captures are written to .vitest/
// for the pull request. The device hub is not part of this test: useDeviceState returns a fixture device state and the
// phone's stream view is replaced by a drawn screen (DeviceLiveView itself is covered by its own tests).
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot, type Root } from "react-dom/client";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import { page } from "vitest/browser";

const fixture = vi.hoisted(() => ({
  device: {
    hostStatus: "ready",
    hostStatuses: {},
    hosts: [{ id: "local", label: "This Mac", kind: "local", platforms: [], hubInstalled: true, agentDeviceInstalled: true }],
    devices: [{ hostId: "local", id: "SIM-DEV", name: "GOAT Dev iPhone", platform: "ios", physical: false, booted: true, version: "iOS 26.2", state: "booted" }],
    sessions: [{ threadId: "t-billing", hostId: "local", deviceId: "SIM-DEV", platform: "ios", openedAt: "2026-12-12T00:00:00Z" }],
    bootedBy: [],
    bootingDevices: [],
    onboardingCompleted: true,
    agentAccessEnabled: true,
    hubBasePath: "/api/device-hub",
    revision: 1,
  },
}));
vi.mock("../state/device.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/device.ts")>();
  return { ...actual, useDeviceState: () => ({ state: fixture.device, loaded: true, error: null, refresh: () => {} }) };
});
vi.mock("../device/DeviceLiveView.tsx", () => ({
  DeviceLiveView: (props: { deviceName?: string }) => {
    const canvas = document.createElement("canvas");
    canvas.width = 390;
    canvas.height = 844;
    const g = canvas.getContext("2d");
    if (g) {
      g.fillStyle = "#f2f2f7"; g.fillRect(0, 0, 390, 844);
      g.fillStyle = "#111"; g.font = "600 34px -apple-system, sans-serif"; g.fillText("Settings", 20, 110);
      const rows = ["Wi-Fi", "Bluetooth", "Notifications", "Developer", "Privacy & Security"];
      rows.forEach((label, i) => { g.fillStyle = "#fff"; g.fillRect(16, 150 + i * 56, 358, 50); g.fillStyle = "#111"; g.font = "17px -apple-system, sans-serif"; g.fillText(label, 32, 181 + i * 56); });
    }
    return (
      <div className="flex size-full items-center justify-center" data-test-phone={props.deviceName}>
        <img data-device-screen="" alt="" src={canvas.toDataURL("image/png")} style={{ height: "100%", aspectRatio: "390 / 844", borderRadius: 36, border: "10px solid #1c1c1e" }} />
      </div>
    );
  },
}));

const { preloadWorkspaceRoutes } = await import("../app/workspaceRoutes.tsx");
const { V1I18n } = await import("~/surfaces.ts");
const { App } = await import("../App");
const { HostProvider } = await import("../host/HostProvider");
const { HostClient } = await import("../host/client");
const { memoryStorage } = await import("../host/outbox");
const { demoWorld } = await import("../host/demoWorld");
const { FakeHost, item, line } = await import("../host/fakeHost");
const { UiStore } = await import("../ui-state/uiState");
const { GOAT2_ENVIRONMENT_ID } = await import("../environment.ts");

let fake: InstanceType<typeof FakeHost>;
let client: InstanceType<typeof HostClient>;
let root: Root;
let host: HTMLDivElement;
const B = "t-billing";
const q = <T extends Element = HTMLElement>(selector: string) => document.querySelector<T>(selector);

function browserFrame(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 1280;
  canvas.height = 800;
  const g = canvas.getContext("2d");
  if (g) {
    g.fillStyle = "#ffffff"; g.fillRect(0, 0, 1280, 800);
    g.fillStyle = "#f6f8fa"; g.fillRect(0, 0, 1280, 64);
    g.fillStyle = "#1f2328"; g.font = "600 22px -apple-system, sans-serif"; g.fillText("goat-si / goat  ·  Pull request #5531", 32, 40);
    g.font = "600 30px -apple-system, sans-serif"; g.fillText("feat(web): Stage Mode", 32, 130);
    const checks = ["Repo Hygiene", "PR Fast Gate", "Fast TypeScript checks", "Fast Rust check"];
    checks.forEach((name, i) => {
      g.fillStyle = "#d0d7de"; g.fillRect(32, 180 + i * 72, 1216, 1);
      g.fillStyle = "#1a7f37"; g.beginPath(); g.arc(52, 216 + i * 72, 9, 0, Math.PI * 2); g.fill();
      g.fillStyle = "#1f2328"; g.font = "20px -apple-system, sans-serif"; g.fillText(name, 76, 223 + i * 72);
    });
    g.fillStyle = "#1f883d"; g.fillRect(1040, 520, 208, 48);
    g.fillStyle = "#ffffff"; g.font = "600 18px -apple-system, sans-serif"; g.fillText("Squash and merge", 1068, 551);
  }
  return canvas.toDataURL("image/jpeg", 0.9).split(",")[1] ?? "";
}

beforeAll(() => preloadWorkspaceRoutes());

beforeAll(async () => {
  await page.viewport(1440, 900);
  const world = demoWorld();
  const thread = world.threads[B];
  if (!thread) throw new Error("demo world has no t-billing");
  const now = new Date().toISOString();
  thread.lines.push(
    line(0, now, { type: "item.completed", runId: "run-b2", engineLocator: null, item: item(B, "run-b2", "b2-plan", now, { type: "todo_list", planId: "plan-stage", steps: [
      { id: "s1", text: "Reproduce the flicker in the dev build", status: "completed" },
      { id: "s2", text: "Check the PR checks on GitHub", status: "running" },
      { id: "s3", text: "Verify Settings on the simulator", status: "pending" },
    ] }) }),
    line(0, now, { type: "item.completed", runId: "run-b2", engineLocator: null, item: item(B, "run-b2", "b2-screen", now, { type: "dynamic_tool", toolName: "goat_screen_run", input: null, outputOmitted: true, outputMeta: { screenRun: {
      title: "Inspect PR checks", status: "completed", durationMs: 1240, actionCount: 3,
      targets: [{ kind: "tab", label: "github.com", tabId: "tab-gh" }],
      calls: [
        { method: "navigate_tab", verb: "open", subject: { kind: "tab", label: "github.com" }, outcome: "confirmed", durationMs: 320 },
        { method: "click", verb: "click", subject: { kind: "tab", label: "github.com" }, outcome: "confirmed", durationMs: 95 },
        { method: "press_key", verb: "press key", shortcut: "cmd+r", outcome: "confirmed", durationMs: 40 },
      ],
    } } }) }),
  );
  thread.lines = thread.lines.map((entry, n) => ({ ...entry, seq: n + 1 }));
  thread.card = { ...thread.card, status: "running", activeRunId: "run-b2", updatedAt: now, appliedSeq: thread.lines.length };
  fake = new FakeHost(world);
  client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "integration" });
  const ui = new UiStore({ mode: "threads", threadId: B, sidebarOpen: true }, null);
  host = document.createElement("div");
  host.style.cssText = "width:1440px;height:900px";
  document.body.append(host);
  root = createRoot(host);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1I18n><App ui={ui} scene={null} /></V1I18n></HostProvider>);
  await vi.waitFor(() => expect(q('[data-timeline="' + B + '"]')).not.toBeNull(), { timeout: 20000 });
  await vi.waitFor(() => expect(client.getSnapshot().state.threads[B]?.subId).toBeTruthy(), { timeout: 20000 });
}, 60000);

afterAll(() => {
  root.unmount();
  client.close();
  host.remove();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
});

async function capture(name: string) {
  await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  await page.screenshot({ path: "../../../.vitest/p15-4-stage-" + name + ".png" });
}

it("opens the 38 / 62 stage from the thread header with the live tab, Glow HUD, plan and actions, then the phone with its owner badge", async () => {
  await vi.waitFor(() => expect(q("[data-stage-toggle]")).not.toBeNull(), { timeout: 20000 });
  // The agent acts on the tab (its cursor's target is the tab's runtime id), so the tab is the surface it works on.
  fake.emitAgentCursor(B, { identity: { environmentId: GOAT2_ENVIRONMENT_ID, runId: "run-b2", turnId: "turn-b2", targetId: JSON.stringify([GOAT2_ENVIRONMENT_ID, B, null, "tab-gh"]), generation: 1, sequence: 1 }, phase: "acting", point: { fx: 0.86, fy: 0.68 } } as never);
  q<HTMLButtonElement>("[data-stage-toggle]")?.click();
  await vi.waitFor(() => expect(q("[data-stage-surface-pane]")).not.toBeNull(), { timeout: 20000 });
  await vi.waitFor(() => expect(q("[data-stage-surface-tab='browser'][aria-selected='true']")).not.toBeNull(), { timeout: 10000 });
  await vi.waitFor(() => expect(fake.getPreviewFrameSubscriptions().some((sub) => sub.threadId === B)).toBe(true), { timeout: 20000 });
  fake.emitPreviewFrame(B, { type: "frame", seq: 1, width: 1280, height: 800, mime: "image/jpeg", data: browserFrame(), capturedAt: Date.now() } as never);
  await vi.waitFor(() => expect(q("[data-stage-surface-pane] img[data-live-frame]")).not.toBeNull(), { timeout: 10000 });
  await vi.waitFor(() => expect(q("[data-stage-hud-ring]")).not.toBeNull(), { timeout: 10000 });
  const canvas = q("[data-started-thread-canvas]")!.getBoundingClientRect().width;
  const stage = q("[data-stage-surface-pane]")!.getBoundingClientRect().width;
  const transcript = q("[data-stage-transcript-column]")!.getBoundingClientRect().width;
  expect(Math.abs(stage / canvas - 0.62)).toBeLessThan(0.005);
  expect(Math.abs(transcript / canvas - 0.38)).toBeLessThan(0.005);
  expect(q("[data-stage-hud-keystroke]")?.textContent).toBe("⌘R");
  expect(q("[data-stage-plan-step='running']")?.textContent).toContain("Check the PR checks on GitHub");
  expect(document.querySelectorAll("[data-stage-action]").length).toBe(3);
  expect(q('aside[aria-label="Agents on screen"]')).toBeNull();
  await capture("browser-light");
  const phoneTab = [...document.querySelectorAll<HTMLButtonElement>("[data-stage-surface-tab='device']")][0];
  phoneTab?.click();
  await vi.waitFor(() => expect(q("[data-test-phone='GOAT Dev iPhone']")).not.toBeNull());
  expect(q("[data-stage-boot-badge]")?.textContent).toContain("Booted by you — GOAT will not shut down");
  await capture("phone-light");
  document.documentElement.classList.add("dark");
  document.documentElement.setAttribute("data-theme", "dark");
  await capture("phone-dark");
  [...document.querySelectorAll<HTMLButtonElement>("[data-stage-surface-tab='browser']")][0]?.click();
  // The tab's picture subscribes again when it comes back; the host sends its next frame.
  await vi.waitFor(() => expect(fake.getPreviewFrameSubscriptions().some((sub) => sub.threadId === B)).toBe(true), { timeout: 10000 });
  fake.emitPreviewFrame(B, { type: "frame", seq: 2, width: 1280, height: 800, mime: "image/jpeg", data: browserFrame(), capturedAt: Date.now() } as never);
  await vi.waitFor(() => expect(q("[data-stage-hud-ring]")).not.toBeNull(), { timeout: 10000 });
  await capture("browser-dark");
}, 60000);
