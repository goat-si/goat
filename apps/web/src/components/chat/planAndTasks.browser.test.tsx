import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { StageRail, type StageCopy } from "../../features/stage/index.ts";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { V1Boundary } from "../../V1Boundary";
import ChatMarkdown from "../ChatMarkdown";
import { ComposerTasksDrawer, type ComposerTaskStep } from "./ComposerTasksBadge";
import { ProposedPlanCard } from "./ProposedPlanCard";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.documentElement.classList.remove("dark");
  setWebLocaleForTest(null);
});

async function mount(content: ReactNode): Promise<HTMLElement> {
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    box.remove();
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1Boundary style={{ width: 640, padding: 24 }}>{content}</V1Boundary>
      </HostProvider>,
    );
  });
  return box;
}

const STEPS: ComposerTaskStep[] = [
  { step: "Read the code", status: "completed", durationMs: 42_000 },
  { step: "Move the rows", status: "inProgress" },
  { step: "Clean up", status: "pending" },
];
const tasks = (
  <ComposerTasksDrawer onCollapse={() => {}} progress={{ step: "Move the rows", completedSteps: 1, totalSteps: 3, live: true }} steps={STEPS} />
);

/** The painted colour of a CSS colour laid over another one. */
function paint(...colors: string[]): [number, number, number] {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const g = canvas.getContext("2d", { willReadFrequently: true })!;
  for (const color of colors) {
    g.fillStyle = color;
    g.fillRect(0, 0, 1, 1);
  }
  const [r = 0, gr = 0, b = 0] = g.getImageData(0, 0, 1, 1).data;
  return [r, gr, b];
}

function contrast(foreground: string, background: string): number {
  const luminance = (color: [number, number, number]) => {
    const [r, g, b] = color.map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)) as [number, number, number];
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const [light, dark] = [luminance(paint(background, foreground)), luminance(paint(background))].toSorted((a, b) => b - a) as [number, number];
  return (light + 0.05) / (dark + 0.05);
}

it.each(["light", "dark"] as const)("keeps every task readable, done and waiting ones too, in %s", async (theme) => {
  document.documentElement.classList.toggle("dark", theme === "dark");
  const box = await mount(tasks);
  const surface = getComputedStyle(box.querySelector("[data-composer-banner-surface]")!, "::before").backgroundColor;
  const rows = [...box.querySelectorAll<HTMLElement>("[data-composer-tasks-list] li")];
  expect(rows).toHaveLength(3);
  for (const row of rows) {
    const text = row.querySelector<HTMLElement>("[data-slot=composer-banner-content]")!;
    const time = row.querySelector<HTMLElement>("[data-composer-task-duration]")!;
    const mark = row.querySelector<HTMLElement>("[data-slot=composer-banner-icon]")!;
    expect(contrast(getComputedStyle(text).color, surface), text.textContent ?? "").toBeGreaterThanOrEqual(4.5);
    expect(contrast(getComputedStyle(time).color, surface), "time of " + text.textContent).toBeGreaterThanOrEqual(4.5);
    expect(contrast(getComputedStyle(mark).color, surface), "mark of " + text.textContent).toBeGreaterThanOrEqual(3);
  }
});

it("names the tasks and their states in the person's language", async () => {
  setWebLocaleForTest("ko");
  const box = await mount(tasks);
  const strip = box.querySelector<HTMLElement>("[data-composer-tasks-badge]")!;
  await expect.poll(() => strip.textContent).toContain("작업");
  expect(strip.textContent).not.toContain("Tasks");
  expect(strip.getAttribute("aria-label")).toBe("작업 접기: 작업 1/3. 현재: Move the rows");
  const list = box.querySelector<HTMLElement>("[data-composer-tasks-list]")!;
  expect(list.getAttribute("aria-label")).toBe("작업 체크리스트, 작업 1/3");
  expect([...list.querySelectorAll(".sr-only")].map((el) => el.textContent)).toEqual(["완료됨: ", "진행 중: ", "대기 중: "]);
  expect(list.textContent).toContain("지금");
});

it("says whether a long plan is unfolded", async () => {
  const plan = ["# Offline mode", "", ...Array.from({ length: 24 }, (_, i) => "- Step " + (i + 1))].join("\n");
  const box = await mount(<ProposedPlanCard planMarkdown={plan} environmentId={GOAT2_ENVIRONMENT_ID} cwd={undefined} workspaceRoot={undefined} />);
  const fold = () => [...box.querySelectorAll("button")].find((button) => /(Expand|Collapse) plan/.test(button.textContent ?? ""))!;
  expect(fold().getAttribute("aria-expanded")).toBe("false");
  await act(async () => fold().click());
  expect(fold().textContent).toBe("Collapse plan");
  expect(fold().getAttribute("aria-expanded")).toBe("true");
});

it("speaks the state of each step in the stage's plan, where the mark is only drawn", async () => {
  const copy = { railLabel: "Plan and actions", plan: "Plan", actions: "Actions", noActions: "No actions yet", planStatus: { completed: "Completed", running: "In progress", pending: "Pending" } } as unknown as StageCopy;
  const box = await mount(
    <StageRail copy={copy} actions={[]} plan={[{ id: "1", text: "Read", status: "completed" }, { id: "2", text: "Move", status: "running" }, { id: "3", text: "Clean", status: "pending" }]} />,
  );
  expect([...box.querySelectorAll("[data-stage-plan-step]")].map((step) => step.textContent)).toEqual(["Completed: Read", "In progress: Move", "Pending: Clean"]);
});

it.each(["light", "dark"] as const)("draws a finished checklist box as clearly as a running one in %s", async (theme) => {
  document.documentElement.classList.toggle("dark", theme === "dark");
  const box = await mount(<ChatMarkdown text={"- [x] Done\n- [~] Running\n- [ ] Waiting"} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} isStreaming={false} />);
  await expect.poll(() => box.querySelectorAll("li.task-list-item")).toHaveLength(3);
  const well = getComputedStyle(document.documentElement).getPropertyValue("--surface-well");
  const [done, waiting] = [...box.querySelectorAll<HTMLInputElement>("input[type=checkbox]")] as [HTMLInputElement, HTMLInputElement];
  expect(contrast(getComputedStyle(done).backgroundColor, well)).toBeGreaterThanOrEqual(3);
  expect(contrast(getComputedStyle(waiting).borderTopColor, well)).toBeGreaterThanOrEqual(3);
  expect(done.getBoundingClientRect().width).toBe(box.querySelector("[data-markdown-task-in-progress]")!.getBoundingClientRect().width);
});
