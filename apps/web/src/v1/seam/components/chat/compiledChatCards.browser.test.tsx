// Compiled-path tests for chat cards React Compiler compiles since batch 2 of the bailout cleanup (devlog
// 2026-12-09-web-react-compiler-bailouts-batch2). The browser project builds with the compiler, as the app ships.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { EnvironmentId, ProviderInstanceId, ThreadId, TurnItemId, type Handoff } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import type { TimelineRowSharedState } from "../../../components/chat/timelineRowContext";
import { TimelineRowCtx } from "../../../components/chat/timelineRowContext";
import { V1Boundary } from "../../V1Boundary";
import { HandoffCard } from "./HandoffCard";
import { ThreadAutomationsPanel } from "./ThreadAutomationsPanel";
import { TurnArtifactCardsRow } from "./TurnArtifactCards";
import type { TurnArtifactTarget } from "./turnArtifactTargets";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("env-local");
const THREAD_ID = ThreadId.make("t-compiled-cards");
let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
});

function mount(node: React.ReactNode): HTMLElement {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root!.render(<V1Boundary>{node}</V1Boundary>));
  return host;
}

function deferred() {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

const handoff: Handoff = {
  handoffId: TurnItemId.make("ho-compiled"),
  kind: "approval",
  title: "Approve production deploy",
  reason: "Confirm the release notes before continuing.",
  requestedBy: { threadId: THREAD_ID, providerInstanceId: ProviderInstanceId.make("codex"), path: "deploy.confirm" },
  target: { environmentId: ENV_ID, path: "deploy.confirm" },
  dedupeKey: "deploy:compiled",
  state: "pending",
  expiresAt: null,
  createdAt: DateTime.makeUnsafe("2026-12-01T10:00:00.000Z"),
  actor: { type: "server" },
};

it("HandoffCard take over stays busy until the take-over settles, then reports it", async () => {
  const first = deferred();
  const onTakeOver = vi.fn(() => first.promise);
  const el = mount(<HandoffCard environmentId={ENV_ID} handoff={handoff} inherited={false} onTakeOver={onTakeOver} onResolve={vi.fn()} />);
  const takeOver = () => el.querySelector<HTMLButtonElement>("[data-handoff-take-over]")!;
  await act(async () => takeOver().click());
  expect(takeOver().textContent).toBe("Taking over...");
  expect(takeOver().disabled).toBe(true);
  await act(async () => takeOver().click());
  expect(onTakeOver).toHaveBeenCalledTimes(1);
  await act(async () => first.resolve());
  expect(el.textContent).toContain("Switched control to you.");
  expect(takeOver().disabled).toBe(false);
});

it("HandoffCard take over shows the error and frees the buttons when it fails", async () => {
  const first = deferred();
  const el = mount(<HandoffCard environmentId={ENV_ID} handoff={handoff} inherited={false} onTakeOver={() => first.promise} onResolve={vi.fn()} />);
  const takeOver = () => el.querySelector<HTMLButtonElement>("[data-handoff-take-over]")!;
  await act(async () => takeOver().click());
  await act(async () => first.reject(new Error("Desktop is locked")));
  expect(el.textContent).toContain("Desktop is locked");
  expect(takeOver().textContent).toBe("Take over");
  expect(takeOver().disabled).toBe(false);
});

it("ThreadAutomationsPanel keeps one action at a time and clears busy after a failed run", async () => {
  const run = deferred();
  const onRunNow = vi.fn(() => run.promise);
  const onToggleEnabled = vi.fn(async () => {});
  const automations = [{ id: "auto-1", title: "Nightly check", cadence: "Every day at 09:00", status: "success" as const, enabled: true }];
  const el = mount(<ThreadAutomationsPanel threadId="t-compiled" automations={automations} onRunNow={onRunNow} onToggleEnabled={onToggleEnabled} />);
  const runBtn = () => el.querySelector<HTMLButtonElement>('button[aria-label="Run Nightly check now"]')!;
  const toggle = () => el.querySelector<HTMLButtonElement>('button[role="switch"]')!;
  await act(async () => runBtn().click());
  // While the run is in flight the toggle is ignored.
  await act(async () => toggle().click());
  expect(onToggleEnabled).not.toHaveBeenCalled();
  await act(async () => run.reject(new Error("Scheduler offline")));
  expect(el.textContent).toContain("Scheduler offline");
  await act(async () => toggle().click());
  expect(onToggleEnabled).toHaveBeenCalledWith("auto-1", false);
});

it("TurnArtifactCardsRow shows one chip per artifact at its newest version", () => {
  const targets: TurnArtifactTarget[] = [
    { key: "call-1", artifactId: "art-plan", version: 1, title: "Plan", kind: "markdown", change: "created" },
    { key: "call-2", artifactId: "art-plan", version: 2, title: "Plan", kind: "markdown", change: "updated" },
    { key: "call-3", artifactId: "art-chart", version: 1, title: "Chart", kind: "chart_json", change: "created" },
  ];
  const ctx = { threadRef: null, activeThreadEnvironmentId: ENV_ID, turnItemSource: undefined } as unknown as TimelineRowSharedState;
  const row = { kind: "artifact-cards", id: "artifact-cards:m1", createdAt: "2026-12-01T10:00:00.000Z", runId: null, targets } as unknown as Parameters<typeof TurnArtifactCardsRow>[0]["row"];
  const el = mount(<TimelineRowCtx value={ctx}><TurnArtifactCardsRow row={row} /></TimelineRowCtx>);
  const chips = [...el.querySelectorAll<HTMLElement>("[data-artifact-chip]")];
  expect(chips.map((chip) => chip.getAttribute("data-artifact-chip"))).toEqual(["art-plan", "art-chart"]);
  expect(chips[0]?.getAttribute("data-artifact-chip-version")).toBe("2");
});
