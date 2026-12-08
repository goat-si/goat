// @vitest-environment jsdom
// The decommission dialog (#4437): nothing runs before a preview and the typed device id; changing an option drops the
// preview; a live waiting decommission offers Abort.
import { act } from "react";
import { createRoot } from "react-dom/client";
import type { MachineDecommissionRecord } from "@goat2/contracts-rs";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { FleetDecommissionDialog, type FleetDecommissionDialogProps } from "./FleetDecommissionDialog.tsx";
import { defaultDecommissionOptions } from "./fleetDecommissionClient.ts";

afterEach(() => {
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

const STAGES = ["drain", "wait_runs", "uninstall_wipe", "pen_leave", "fleet_forget", "poweroff_hook"] as const;

function rec(state: MachineDecommissionRecord["state"], dryRun: boolean): MachineDecommissionRecord {
  return {
    nodeId: "cc-11",
    options: defaultDecommissionOptions(),
    state,
    dryRun,
    stages: STAGES.map((stage) => ({
      stage,
      status: stage === "poweroff_hook" ? "skipped" : state === "waiting" && stage === "wait_runs" ? "waiting" : "pending",
      attempts: 0,
      ...(stage === "uninstall_wipe" ? { data: { wipe: [{ category: "worktrees", path: "/home/me/.goat2/worktrees", exists: true }] } } : {}),
    })),
    createdAtMs: 1,
    updatedAtMs: 2,
  };
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function setValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  act(() => {
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function button(label: string): HTMLButtonElement {
  const b = [...document.querySelectorAll("button")].find((x) => x.textContent?.trim() === label);
  if (!b) throw new Error(`no button ${label}: ${document.body.textContent}`);
  return b as HTMLButtonElement;
}

function mount(props: Partial<FleetDecommissionDialogProps> & Pick<FleetDecommissionDialogProps, "onRequest">) {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const onClose = vi.fn();
  act(() =>
    root.render(<FleetDecommissionDialog machineId="cc-11" machineLabel="CC 11" record={undefined} onClose={onClose} {...props} />),
  );
  return { container, onClose, root };
}

describe("FleetDecommissionDialog", () => {
  it("needs a preview and the typed device id before it decommissions", async () => {
    setWebLocaleForTest("en");
    const onRequest = vi.fn<FleetDecommissionDialogProps["onRequest"]>((_, action) =>
      Promise.resolve(action.kind === "preview" ? rec("planned", true) : rec("waiting", false)),
    );
    const { container } = mount({ onRequest });
    expect(button("Decommission").disabled).toBe(true);
    expect(container.textContent).toContain("Preview the plan first");

    act(() => button("Preview").click());
    await flush();
    expect(onRequest).toHaveBeenLastCalledWith(expect.objectContaining({ mode: "wait_for_active_runs" }), { kind: "preview" });
    expect(document.querySelectorAll("[data-decommission-stage]")).toHaveLength(6);
    expect(document.querySelector("[data-decommission-paths]")?.textContent).toContain("/home/me/.goat2/worktrees");
    const confirm = document.querySelector("[data-decommission-confirm]") as HTMLInputElement;
    setValue(confirm, "CC 11");
    expect(button("Decommission").disabled).toBe(true);
    setValue(confirm, "cc-11");
    expect(button("Decommission").disabled).toBe(false);

    act(() => button("Decommission").click());
    await flush();
    expect(onRequest).toHaveBeenLastCalledWith(expect.anything(), { kind: "run", confirm: "cc-11" });
    expect(document.querySelector("[data-decommission-stages]")?.getAttribute("data-decommission-stages")).toBe("waiting");
    expect(button("Abort")).toBeDefined();
  });

  it("drops the preview when an option changes, and the data folder forces uninstall and leaving", async () => {
    setWebLocaleForTest("en");
    const onRequest = vi.fn<FleetDecommissionDialogProps["onRequest"]>(() => Promise.resolve(rec("planned", true)));
    mount({ onRequest });
    act(() => button("Preview").click());
    await flush();
    expect(document.querySelector("[data-decommission-confirm]")).not.toBeNull();
    const leave = document.querySelector('[data-decommission-option="leaveMesh"]') as HTMLInputElement;
    act(() => leave.click());
    expect(document.querySelector("[data-decommission-confirm]")).toBeNull();
    expect(button("Decommission").disabled).toBe(true);
    act(() => (document.querySelector('[data-decommission-option="wipe.goatData"]') as HTMLInputElement).click());
    expect(leave.checked).toBe(true);
    expect(leave.disabled).toBe(true);
    expect((document.querySelector('[data-decommission-option="uninstall"]') as HTMLInputElement).checked).toBe(true);
  });

  it("shows a live waiting decommission and aborts it", async () => {
    setWebLocaleForTest("en");
    const onRequest = vi.fn<FleetDecommissionDialogProps["onRequest"]>(() => Promise.resolve({ ...rec("aborted", false), updatedAtMs: 3 }));
    mount({ onRequest, record: rec("waiting", false) });
    expect([...document.querySelectorAll("button")].some((b) => b.textContent === "Preview")).toBe(false);
    act(() => button("Abort").click());
    await flush();
    expect(onRequest).toHaveBeenLastCalledWith(expect.anything(), { kind: "abort" });
  });

  it("shows the host's refusal", async () => {
    setWebLocaleForTest("en");
    const onRequest = vi.fn<FleetDecommissionDialogProps["onRequest"]>(() => Promise.reject(new Error("No power-off hook is configured")));
    mount({ onRequest });
    act(() => button("Preview").click());
    await flush();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("No power-off hook is configured");
  });
});
