// The workflow card in a real browser: layout at phone and desktop width, what opens by itself, and its actions.
import { projectWorkflowRun, type WorkflowRunView } from "@goat2/client/runtime/state/workflowRun";
import { useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, it, onTestFinished, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { demoWorkflowRun, type DemoWorkflowScene } from "../../host/demoWorkflow.ts";
import { V1Boundary } from "../../V1Boundary";
import { WorkflowCard, type WorkflowCardProps } from "./WorkflowCard.tsx";
import { useWorkflowDisclosure } from "./workflowDisclosure.ts";

const view = (scene: DemoWorkflowScene, taskStatus?: string) => projectWorkflowRun(demoWorkflowRun(scene), taskStatus);

function mount(run: WorkflowRunView, extra: Partial<WorkflowCardProps> = {}, width = 720) {
  const host = document.createElement("div");
  host.style.width = `${width}px`;
  document.body.append(host);
  const root = createRoot(host);
  onTestFinished(() => { root.unmount(); host.remove(); });
  let show: (next: { run: WorkflowRunView; extra: Partial<WorkflowCardProps> }) => void = () => {};
  function Card() {
    const [shown, setShown] = useState({ run, extra });
    show = setShown;
    const [kept] = useState(() => new Set<string>());
    const disclosure = useWorkflowDisclosure(kept);
    return (
      <WorkflowCard run={shown.run} id="w" fallbackName={null} startedAt={null} endedAt={null} prompt={"export const meta = {\n};"} resumesAt={null}
        disclosure={disclosure} onOpenAgent={() => {}} stop={null} next={null} {...shown.extra} />
    );
  }
  flushSync(() => root.render(<V1Boundary><Card /></V1Boundary>));
  return { host, show: (next: WorkflowRunView, more: Partial<WorkflowCardProps> = extra) => flushSync(() => show({ run: next, extra: more })) };
}
const phases = (host: HTMLElement) => [...host.querySelectorAll<HTMLElement>("button.workflow-phase-head")];
const open = (host: HTMLElement) => phases(host).map((head) => head.getAttribute("aria-expanded") === "true");

it("opens the running phase, closes it when it ends, and leaves what the person chose alone", () => {
  const { host, show } = mount(view("running"));
  expect(open(host)).toEqual([false, true]);
  flushSync(() => phases(host)[0]!.click());
  expect(open(host)).toEqual([true, true]);
  // The run ends well: the whole card folds to its header.
  show(view("finished"));
  expect(host.querySelector(".workflow-body")).toBeNull();
  flushSync(() => host.querySelector<HTMLElement>(".workflow-toggle")!.click());
  expect(open(host)).toEqual([true, false, false]);
});

it("lists five agents of a phase first, the failed one on top, and the rest on request", () => {
  const opened = vi.fn();
  const { host } = mount(view("running"), { onOpenAgent: opened });
  const names = () => [...host.querySelectorAll(".workflow-agent-name")].map((name) => name.textContent);
  expect(names()).toEqual(["tax/region.ts", "export/csv.ts", "webhooks/stripe.ts", "email/receipt.ts", "admin/adjust.ts"]);
  flushSync(() => host.querySelector<HTMLElement>(".workflow-agents .workflow-more")!.click());
  expect(names()).toHaveLength(8);
  host.querySelector<HTMLElement>(".workflow-agent")!.click();
  expect(opened).toHaveBeenCalledWith(expect.objectContaining({ agentId: "agent-5", label: "tax/region.ts" }));
});

it("counts a running agent's time from its start, and keeps the reported time of one that ended", () => {
  const start = new Date(Date.now() - 125_000).toISOString();
  const { host } = mount(view("running"), { agentStarts: new Map([["agent-6", start], ["agent-5", start]]) });
  const end = (name: string) => host.querySelector(`[aria-label="Open ${name}"] .workflow-agent-end`)?.textContent;
  expect(end("export/csv.ts")).toMatch(/^2m [5-9]s$/u);
  expect(end("tax/region.ts")).toBe("41s");
  expect(end("webhooks/stripe.ts")).toBe("57s");
});

it("names the failures of a closed phase without their stack traces", () => {
  const { host } = mount(view("running"));
  flushSync(() => phases(host)[1]!.click());
  expect(host.querySelector(".workflow-failures")?.textContent).toBe("tax/region.ts Error: the tax table for region EU-7 could not be read");
});

it("says each state in words and keeps red for failures", () => {
  const color = (el: Element | null) => getComputedStyle(el!).color;
  const { host, show } = mount(view("running", "cancelled"));
  const status = () => host.querySelector(".workflow-status");
  expect(status()?.textContent).toBe("Stopped");
  const neutral = color(status());
  show(view("running", "failed"));
  expect(status()?.textContent).toBe("Failed");
  expect(color(status())).not.toBe(neutral);
  expect(color(status())).toBe(color(host.querySelector(".workflow-meta [data-danger]")));
});

it("keeps Stop focusable while it stops, sends it once and says why it failed", async () => {
  const onStop = vi.fn();
  const { host, show } = mount(view("running"), { stop: { stopping: false, error: null, onStop } });
  const stop = page.elementLocator(host).getByRole("button", { name: "Stop Billing audit" });
  await userEvent.click(stop);
  expect(onStop).toHaveBeenCalledTimes(1);
  show(view("running"), { stop: { stopping: true, error: null, onStop } });
  const busy = host.querySelector<HTMLElement>(".workflow-stop")!;
  expect(busy.getAttribute("aria-busy")).toBe("true");
  busy.click();
  expect(onStop).toHaveBeenCalledTimes(1);
  expect(document.activeElement).toBe(busy);
  show(view("running"), { stop: { stopping: false, error: "It had already ended.", onStop } });
  expect(host.querySelector('[role="alert"]')?.textContent).toBe("It had already ended.");
});

it("offers to resume an interrupted run once", () => {
  const onContinue = vi.fn();
  const { host, show } = mount(view("interrupted"), { next: { kind: "resume", sent: false, onContinue } });
  const button = () => host.querySelector<HTMLElement>(".workflow-continue")!;
  expect(button().textContent).toBe("Resume");
  button().click();
  show(view("interrupted"), { next: { kind: "resume", sent: true, onContinue } });
  button().click();
  expect(onContinue).toHaveBeenCalledTimes(1);
  expect(button().textContent).toBe("Sent");
});

it("shows the script on request, in a region the keyboard can scroll", () => {
  const { host } = mount(view("running"));
  expect(host.querySelector("pre")).toBeNull();
  flushSync(() => host.querySelector<HTMLElement>(".workflow-script .workflow-more")!.click());
  expect(host.querySelector("pre")?.textContent).toBe("export const meta = {\n};");
  expect(host.querySelector("pre")?.tabIndex).toBe(0);
});

it("asks for a script this client does not hold, and says so when there is none", () => {
  const onLoadPrompt = vi.fn();
  const { host, show } = mount(view("running"), { prompt: null, onLoadPrompt });
  flushSync(() => host.querySelector<HTMLElement>(".workflow-script .workflow-more")!.click());
  expect(onLoadPrompt).toHaveBeenCalledTimes(1);
  expect(host.querySelector('.workflow-script [role="status"]')?.textContent).toBe("Loading the script");
  show(view("running"), { prompt: "", onLoadPrompt });
  expect(host.querySelector('.workflow-script [role="status"]')?.textContent).toBe("The script is not available");
});

it("fits a phone: no sideways overflow, no tokens under 360px, 44px targets and 12px text", async () => {
  await page.viewport(390, 844);
  onTestFinished(() => page.viewport(1280, 900));
  const { host } = mount(view("running"), { stop: { stopping: false, error: null, onStop: () => {} } }, 340);
  const card = host.querySelector<HTMLElement>(".workflow-card")!;
  expect(card.scrollWidth).toBeLessThanOrEqual(card.clientWidth);
  expect(getComputedStyle(host.querySelector(".workflow-agent-tokens")!).display).toBe("none");
  for (const target of card.querySelectorAll<HTMLElement>("button")) expect(target.getBoundingClientRect().height, target.className).toBeGreaterThanOrEqual(44);
  for (const text of card.querySelectorAll<HTMLElement>("span, p")) expect(Number.parseFloat(getComputedStyle(text).fontSize)).toBeGreaterThanOrEqual(12);
});

it("moves transform and opacity only, and nothing with Reduce motion", () => {
  const { host } = mount(view("running"));
  const moving = () => [...host.querySelectorAll<HTMLElement>(".workflow-card *")].map((el) => getComputedStyle(el));
  for (const style of moving()) {
    if (style.transitionDuration.split(", ").some((time) => time !== "0s")) expect(style.transitionProperty).not.toMatch(/all|box-shadow|width|height/u);
    expect(style.willChange).toBe("auto");
  }
  const strip = host.querySelector(".workflow-strip > span")!;
  expect(getComputedStyle(strip).transitionProperty).toBe("transform");
  document.documentElement.setAttribute("data-reduced-motion", "true");
  onTestFinished(() => document.documentElement.removeAttribute("data-reduced-motion"));
  expect(getComputedStyle(host.querySelector(".workflow-glyph[data-moving] svg")!).animationName).toBe("none");
  expect(Number.parseFloat(getComputedStyle(strip).transitionDuration)).toBeLessThan(0.001);
});
