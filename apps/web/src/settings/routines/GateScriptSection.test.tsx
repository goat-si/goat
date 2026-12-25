// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { GateScriptSection, parseGateTimeoutSecondsToMs, type DraftGateScriptSectionProps } from "./GateScriptSection.tsx";
import type { GateScriptTest } from "@goat2/contracts-rs";
import type { GateScriptTestInput, RoutineEntry, RoutinesMutationResult } from "./types.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement;

beforeEach(() => {
  setWebLocaleForTest("en");
  container = document.createElement("div");
  document.body.append(container);
});

afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  container.remove();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mount(element: React.ReactElement): void {
  root = createRoot(container);
  act(() => root?.render(element));
}

function button(text: string): HTMLButtonElement {
  const match = Array.from(container.querySelectorAll("button")).find((candidate) => candidate.textContent === text);
  if (!match) throw new Error(`Missing button: ${text}`);
  return match;
}

function field<T extends HTMLElement = HTMLInputElement>(label: string): T {
  const match = Array.from(container.querySelectorAll("label")).find((candidate) => candidate.textContent === label);
  const element = match?.htmlFor ? container.querySelector(`#${CSS.escape(match.htmlFor)}`) : null;
  if (!element) throw new Error(`Missing field: ${label}`);
  return element as T;
}

function change(element: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const prototype = element instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  Object.getOwnPropertyDescriptor(prototype, "value")?.set?.call(element, value);
  act(() => element.dispatchEvent(new Event("input", { bubbles: true })));
}

async function click(element: HTMLElement): Promise<void> {
  await act(async () => {
    element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

async function submit(): Promise<void> {
  const form = container.querySelector("form");
  if (!form) throw new Error("Missing form");
  await act(async () => {
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
}

const saveSuccess = (): RoutinesMutationResult<RoutineEntry> => ({ ok: true });

describe("parseGateTimeoutSecondsToMs", () => {
  it("accepts the full range, preserves the host default for empty input, and rejects invalid values", () => {
    expect(parseGateTimeoutSecondsToMs("")).toEqual({ ok: true, ms: null });
    expect(parseGateTimeoutSecondsToMs("0.1")).toEqual({ ok: true, ms: 100 });
    expect(parseGateTimeoutSecondsToMs("15")).toEqual({ ok: true, ms: 15_000 });
    expect(parseGateTimeoutSecondsToMs("120")).toEqual({ ok: true, ms: 120_000 });
    expect(parseGateTimeoutSecondsToMs("0.01")).toEqual({ ok: false });
    expect(parseGateTimeoutSecondsToMs("120.1")).toEqual({ ok: false });
    expect(parseGateTimeoutSecondsToMs("later")).toEqual({ ok: false });
  });
});

describe("GateScriptSection routine mode", () => {
  it("collapses configured and unconfigured pre-checks into their respective summaries", async () => {
    const onSave = vi.fn(async () => saveSuccess());
    mount(
      <GateScriptSection
        mode="routine"
        routineId="routine-1"
        gateScript="git diff --quiet"
        gateTimeoutMs={2500}
        onSave={onSave}
      />,
    );
    expect(container.querySelector("[data-gate-script-section='routine-1']")?.textContent).toContain("Pre-check");
    expect(container.textContent).toContain("git diff --quiet");
    expect(container.textContent).toContain("2.5s timeout");
    expect(container.querySelector("textarea")).toBeNull();
    await click(button("Configure"));
    expect(field<HTMLTextAreaElement>("Check command").value).toBe("git diff --quiet");
    expect(field("Timeout (seconds)").value).toBe("2.5");

    act(() => root?.render(
      <GateScriptSection mode="routine" routineId="routine-2" gateScript={null} gateTimeoutMs={null} onSave={onSave} />,
    ));
    expect(container.textContent).toContain("No pre-check configured");
    expect(button("Add pre-check")).toBeDefined();
  });

  it("validates an empty command and invalid timeout before calling the host", async () => {
    const onSave = vi.fn(async () => saveSuccess());
    mount(<GateScriptSection mode="routine" routineId="routine-1" gateScript="" gateTimeoutMs={null} onSave={onSave} />);
    await click(button("Add pre-check"));
    await submit();
    expect(container.textContent).toContain("Enter a shell command or remove the pre-check.");
    expect(onSave).not.toHaveBeenCalled();

    change(field<HTMLTextAreaElement>("Check command"), "exit 0");
    change(field("Timeout (seconds)"), "121");
    await submit();
    expect(container.textContent).toContain("Timeout must be between 0.1 and 120 seconds.");
    expect(onSave).not.toHaveBeenCalled();
  });

  it("saves a trimmed command with an integer millisecond timeout and shows confirmation", async () => {
    const onSave = vi.fn(async () => saveSuccess());
    mount(<GateScriptSection mode="routine" routineId="routine-1" gateScript={null} gateTimeoutMs={null} onSave={onSave} />);
    await click(button("Add pre-check"));
    change(field<HTMLTextAreaElement>("Check command"), "  pnpm test -- gate  ");
    change(field("Timeout (seconds)"), "0.1");
    await submit();
    expect(onSave).toHaveBeenCalledWith("routine-1", { gateScript: "pnpm test -- gate", gateTimeoutMs: 100 });
    expect(container.textContent).toContain("Pre-check saved.");
    expect(container.textContent).toContain("0.1s timeout");
  });

  it("removes a configured pre-check with explicit nulls", async () => {
    const onSave = vi.fn(async () => saveSuccess());
    mount(<GateScriptSection mode="routine" routineId="routine-1" gateScript="exit 0" gateTimeoutMs={15_000} onSave={onSave} />);
    await click(button("Configure"));
    await click(button("Remove pre-check"));
    expect(onSave).toHaveBeenCalledWith("routine-1", { gateScript: null, gateTimeoutMs: null });
    expect(container.textContent).toContain("Pre-check removed.");
    expect(container.textContent).toContain("No pre-check configured");
  });

  it("shows a host mutation error without losing the edited command", async () => {
    const onSave = vi.fn(async (): Promise<RoutinesMutationResult<RoutineEntry>> => ({ ok: false, message: "Host denied update" }));
    mount(<GateScriptSection mode="routine" routineId="routine-1" gateScript={null} gateTimeoutMs={null} onSave={onSave} />);
    await click(button("Add pre-check"));
    change(field<HTMLTextAreaElement>("Check command"), "exit 1");
    await submit();
    expect(container.textContent).toContain("Host denied update");
    expect(field<HTMLTextAreaElement>("Check command").value).toBe("exit 1");
  });
});

describe("GateScriptSection test", () => {
  type Tested = Awaited<ReturnType<NonNullable<React.ComponentProps<typeof RoutineSection>["onTest"]>>>;
  function RoutineSection(props: { readonly onTest: (id: string, input: GateScriptTestInput) => Promise<RoutinesMutationResult<GateScriptTest>>; readonly onSave: () => Promise<RoutinesMutationResult<RoutineEntry>> }) {
    return <GateScriptSection mode="routine" routineId="routine-1" gateScript="exit 0" gateTimeoutMs={2000} {...props} />;
  }

  it("runs the edited command without saving it and shows what the agent would read", async () => {
    const onSave = vi.fn(async () => saveSuccess());
    const onTest = vi.fn(async (): Promise<Tested> => ({ ok: true, routine: { outcome: "proceed", output: "2 files changed", durationMs: 12 } }));
    mount(<RoutineSection onSave={onSave} onTest={onTest} />);
    await click(button("Configure"));
    change(field<HTMLTextAreaElement>("Check command"), " git status ");
    await click(button("Test"));
    expect(onTest).toHaveBeenCalledWith("routine-1", { gateScript: "git status", gateTimeoutMs: 2000 });
    expect(onSave).not.toHaveBeenCalled();
    expect(container.querySelector("[data-gate-test='proceed']")?.textContent).toBe("The routine would run.2 files changed");
    // Another command has not been tested.
    change(field<HTMLTextAreaElement>("Check command"), "git diff");
    expect(container.querySelector("[data-gate-test]")).toBeNull();
  });

  it("tells a skip, a broken check and a refused test apart, and tests nothing invalid", async () => {
    const answers: Tested[] = [
      { ok: true, routine: { outcome: "skip", reason: "exit code 1", durationMs: 3 } },
      { ok: true, routine: { outcome: "failed", reason: "timed out", durationMs: 3 } },
      { ok: false, message: "a test of this gate script is still running" },
    ];
    const onTest = vi.fn(async (): Promise<Tested> => answers.shift() ?? { ok: true });
    mount(<RoutineSection onSave={async () => saveSuccess()} onTest={onTest} />);
    await click(button("Configure"));
    for (const shown of ["The routine would not run: exit code 1", "The check did not work: timed out", "a test of this gate script is still running"]) {
      await click(button("Test"));
      expect(container.textContent).toContain(shown);
    }
    change(field<HTMLTextAreaElement>("Check command"), "  ");
    await click(button("Test"));
    expect(onTest).toHaveBeenCalledTimes(3);
    expect(container.textContent).toContain("Enter a shell command");
  });
});

describe("GateScriptSection draft mode", () => {
  function DraftHarness({ onScript, onTimeout }: { readonly onScript: (value: string) => void; readonly onTimeout: (value: string) => void }) {
    const [script, setScript] = useState("");
    const [timeoutSec, setTimeoutSec] = useState("15");
    const props: DraftGateScriptSectionProps = {
      mode: "draft",
      gateScript: script,
      gateTimeoutSeconds: timeoutSec,
      error: script === "invalid" ? "Draft validation error" : null,
      onChangeScript: (value) => { setScript(value); onScript(value); },
      onChangeTimeoutSeconds: (value) => { setTimeoutSec(value); onTimeout(value); },
    };
    return <GateScriptSection {...props} />;
  }

  it("edits controlled draft values and displays create-form validation", async () => {
    const onScript = vi.fn();
    const onTimeout = vi.fn();
    mount(<DraftHarness onScript={onScript} onTimeout={onTimeout} />);
    await click(button("Add pre-check"));
    change(field<HTMLTextAreaElement>("Check command"), "invalid");
    change(field("Timeout (seconds)"), "2.5");
    expect(onScript).toHaveBeenLastCalledWith("invalid");
    expect(onTimeout).toHaveBeenLastCalledWith("2.5");
    expect(field<HTMLTextAreaElement>("Check command").value).toBe("invalid");
    expect(field("Timeout (seconds)").value).toBe("2.5");
    expect(container.textContent).toContain("Draft validation error");
    expect(container.querySelector("form")).toBeNull();
  });
});
