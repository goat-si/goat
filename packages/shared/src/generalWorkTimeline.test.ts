import { describe, expect, it } from "vite-plus/test";
import { generalWorkCopy } from "./generalWorkCopy.ts";
import { projectGeneralWork, type GeneralActivity } from "./generalWorkTimeline.ts";

const call = (id: string, input: string): GeneralActivity => ({
  id, runId: "r", type: "command_execution", input, startedAt: 1000, completedAt: 2000,
});
const live = (items: GeneralActivity[], kind = "general") =>
  projectGeneralWork({ kind, runId: "r", state: "working", items, now: 5000 });

describe("general work", () => {
  it("opts in explicitly and starts before the first message", () => {
    for (const kind of ["", "coding", "unknown"]) expect(live([], kind)).toBeNull();
    expect(live([], "chore")?.steps.map(s => [s.key, s.state])).toEqual([["started", "done"], ["preparing", "active"]]);
  });
  it("folds only adjacent phases and puts commands in details", () => {
    const items = ["rg Kyoto", "cat guide", "aside exec 'travel'", "bash -lc 'ls notes'", "grep x guide",
      "pandoc guide -o guide.pdf", "pdfinfo guide.pdf", "cat report"].map((cmd, i) => call(String(i), cmd));
    const result = live(items);
    expect(result).toEqual(live(items));
    expect(result?.steps.map(s => s.key)).toEqual(["started", "research", "document", "checking", "research"]);
    expect(result?.steps[1]).toMatchObject({ count: 5, elapsedMs: 1000, state: "done" });
    expect(result?.steps[1]?.details.join(" ")).toContain("rg Kyoto");
    expect(result?.steps.at(-1)?.state).toBe("active");
  });
  it("updates a structured plan and retains a report milestone and underlying details", () => {
    const plan = { id: "p", runId: "r", type: "todo_list", steps: [
      { id: "a", text: "Compare fares", status: "running" },
      { id: "b", text: "Make the guide", status: "pending" },
    ] };
    const steps = live([plan, call("1", "rg fares"), { ...plan, id: "p2" },
      { id: "m", type: "dynamic_tool", toolName: "goat_call", runId: "r",
        input: { path: "origin.report", args: { status: "progress", summary: "Fares found" } } }])!.steps;
    expect(steps.filter(s => s.label === "Compare fares")).toHaveLength(1);
    expect(steps.find(s => s.label === "Compare fares")?.details.join(" ")).toContain("rg fares");
    expect(steps.find(s => s.label === "Make the guide")?.state).toBe("upcoming");
    expect(steps.some(s => s.label === "Fares found")).toBe(true);
  });
  it("uses only this run's final answer and attachment on success", () => {
    const answer = { id: "a", type: "assistant_message", runId: "r", text: "Guide ready", attachments: [{ name: "Guide.pdf" }] };
    const input = { kind: "general", items: [call("1", "cat guide"), answer], runId: "r", now: 5000 };
    expect(projectGeneralWork({ ...input, runId: "retry", state: "working" })).toEqual(live([]));
    for (const state of ["waiting", "failed", "stopped", "unknown", "working"] as const) {
      const view = projectGeneralWork({ ...input, state });
      expect(view?.steps.at(-1)?.key).not.toBe("completed");
      expect(view?.result).toBeNull();
    }
    const done = projectGeneralWork({ ...input, state: "completed" });
    expect(done?.steps.at(-1)?.key).toBe("completed");
    expect(done?.result).toMatchObject({ text: "Guide ready", files: ["Guide.pdf"] });
  });
  it("covers all nine locales with the same keys", () => {
    const en = generalWorkCopy("en");
    for (const locale of ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]) {
      const copy = generalWorkCopy(locale);
      expect(copy.started).not.toBe(en.started);
      expect(Object.keys(copy).sort()).toEqual(Object.keys(en).sort());
      expect(Object.values(copy).every(Boolean)).toBe(true);
    }
    expect(generalWorkCopy("ko-KR").details).toBe("세부 기록");
  });
});

it("shows only the latest saved version of a written artifact, never a read or a failed write", () => {
  const ref = (id: string, title: string) => ({ artifact: { artifactId: id, title, version: 1 } });
  const write = { runId: "r", type: "dynamic_tool", status: "completed", toolName: "goat_artifact_create" };
  const view = projectGeneralWork({ kind: "general", runId: "r", now: 1000, state: "completed", items: [
    { ...write, id: "1", outputMeta: ref("art_a", "First draft") },
    { ...write, id: "2", toolName: "goat_call", input: { path: "artifact.update", args: {} }, output: ref("art_a", "Kyoto guide") },
    { ...write, id: "3", toolName: "goat_artifact_read", output: ref("art_b", "Other document") },
    { ...write, id: "4", status: "failed", output: ref("art_c", "Failed") },
  ] });
  expect(view?.result?.files).toEqual(["Kyoto guide"]);
});

it.each(["completed", "failed", "stopped"] as const)("preserves phase details when an unchecked plan ends %s", state => {
  const view = projectGeneralWork({ kind: "general", runId: "r", now: 5000, state, items: [
    { id: "p", runId: "r", type: "proposed_plan", markdown: "- [ ] Review notes" },
    call("one", "cat notes.txt"),
    call("two", "pandoc notes.txt -o guide.pdf"),
  ] });
  expect(view?.steps.map(step => step.key)).toEqual(["started", "research", "document", state]);
  expect(view?.steps.flatMap(step => step.details)).toEqual(["cat notes.txt", "pandoc notes.txt -o guide.pdf"]);
  expect(view?.steps.some(step => step.state === "upcoming")).toBe(false);
});
