// Bot Home > Primary computer on the phone (W2-Pool Step 3): the two availability axes (who answers for the main bot
// vs whether the primary computer is awake) draw as one row while the awake primary is the machine answering and as
// two rows whenever they can differ, and a pick runs the desktop's flow: confirm, Switching, done with Switch back,
// or the host's reason with Try again; another client's change ends a stale done state.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  View: (props: { children?: ReactNode; accessibilityLabel?: string }) => <div aria-label={props.accessibilityLabel}>{props.children}</div>,
}));
vi.mock("../../../components/ui/AppText", () => ({ AppText: (props: { children?: ReactNode }) => <span>{props.children}</span> }));
vi.mock("../../../components/ui/ListRowLayout", () => ({
  ListRowLayout: (props: { icon?: string; label: string; description?: string }) => (
    <div data-icon={props.icon}>
      <span data-row-label="">{props.label}</span>
      <span data-row-description="">{props.description}</span>
    </div>
  ),
}));
vi.mock("../../../components/ui/ListRow", () => ({
  ListRow: (props: { label: string; detail?: string; disabled?: boolean; onPress: () => void }) => (
    <button disabled={props.disabled} data-detail={props.detail} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../../components/ui/ListChoiceRow", () => ({
  ListChoiceRow: (props: { label: string; selected: boolean; onPress: () => void }) => (
    <button role="radio" aria-checked={props.selected} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress: () => void }) => <button onClick={props.onPress}>{props.label}</button>,
}));
vi.mock("./mobilePoolCommand", () => ({ useSetMobilePoolPrimary: () => vi.fn() }));

import { poolAvailability, type PoolBrainStatus, type PoolMachine, type PoolPrimaryOutcome } from "@goat2/client/pool-brain";
import { PoolPrimaryCard, poolPrimaryRows } from "./PoolPrimaryCard";

const machines: PoolMachine[] = [
  { nodeId: "studio", name: "Studio", online: false },
  { nodeId: "laptop", name: "Laptop", online: true },
];
let root: Root | null = null;
let container: HTMLDivElement;

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  vi.unstubAllGlobals();
});

function render(brain: PoolBrainStatus, onSet: (target: string | null) => Promise<PoolPrimaryOutcome>) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container ??= document.createElement("div");
  if (!root) root = createRoot(container);
  act(() => root!.render(<PoolPrimaryCard brain={brain} machines={machines} onSet={onSet} />));
}
const rows = () =>
  [...container.querySelectorAll("[data-icon]")].map((row) => [
    row.getAttribute("data-icon"),
    row.querySelector("[data-row-label]")?.textContent,
    row.querySelector("[data-row-description]")?.textContent,
  ]);
async function press(label: string) {
  const button = [...container.querySelectorAll("button")].find((b) => b.textContent === label);
  expect(button, label).toBeDefined();
  await act(async () => button!.click());
}

it("draws one machine row only while the awake primary computer is the one answering", () => {
  const kinds = (
    [
      { machine: "studio", primary: "studio", answering: "studio" },
      { machine: "laptop", primary: "studio", answering: "laptop", failover: { id: "f", sleepingMachine: "studio", answeredBy: "laptop" } },
      { machine: "laptop", primary: "studio", failover: { id: "f2", sleepingMachine: "studio" } },
      { machine: "laptop" },
      { machine: "laptop", primary: "studio", answering: "laptop" },
    ] satisfies PoolBrainStatus[]
  ).map((brain) => {
    const availability = poolAvailability(brain);
    return [availability.kind, poolPrimaryRows(availability)];
  });
  expect(kinds).toEqual([
    ["primary", "single"],
    ["standIn", "split"],
    ["waiting", "split"],
    ["starting", "split"],
    ["elsewhere", "split"],
  ]);
});

it("names the awake primary computer once, and keeps two rows whenever the axes differ", () => {
  const onSet = vi.fn<(target: string | null) => Promise<PoolPrimaryOutcome>>();
  render({ machine: "studio", primary: "studio", answering: "studio" }, onSet);
  // The answering machine is the awake primary: one row says both, and so does its spoken label.
  expect(rows()).toEqual([["desktopcomputer", "Studio", "Primary computer · Answering now"]]);
  expect(container.querySelector('[aria-label="Answering now: Studio, Primary computer · Awake"]')).not.toBeNull();
  // The machine is named once in the whole card: the picker under a single status row says Auto, not the name again.
  expect(container.textContent?.match(/Studio/g)).toHaveLength(1);
  expect(container.querySelector("[data-detail]")?.getAttribute("data-detail")).toBe("Auto");
  // Chosen by the owner, the picker adds nothing to the row above it.
  render({ machine: "studio", primarySet: "studio", primary: "studio", answering: "studio" }, onSet);
  expect(rows()).toEqual([["desktopcomputer", "Studio", "Primary computer · Answering now"]]);
  expect(container.querySelector("[data-detail]")).toBeNull();
  render({ machine: "laptop", primary: "studio", answering: "laptop", failover: { id: "f", sleepingMachine: "studio", answeredBy: "laptop" } }, onSet);
  expect(rows()).toEqual([
    ["brain", "Laptop", "Answering for the main bot now"],
    ["moon", "Studio", "Primary computer · Asleep or offline"],
  ]);
  render({ machine: "laptop", primary: "studio", failover: { id: "f2", sleepingMachine: "studio" } }, onSet);
  expect(rows()).toEqual([
    ["brain", "No computer is answering", "Messages wait until a computer that can answer is back"],
    ["moon", "Studio", "Primary computer · Asleep or offline"],
  ]);
  render({ machine: "laptop" }, onSet);
  expect(rows()[1]).toEqual(["desktopcomputer", "Not known yet", "Primary computer"]);
  // Another machine answers while the primary's state is unknown: both stay named.
  render({ machine: "laptop", primary: "studio", answering: "laptop" }, onSet);
  expect(rows()).toEqual([
    ["brain", "Laptop", "Answering for the main bot now"],
    ["desktopcomputer", "Studio", "Primary computer"],
  ]);
  expect(onSet).not.toHaveBeenCalled();
});

it("confirms a pick, shows the host's reason with Try again, then Switch back to Auto", async () => {
  const onSet = vi
    .fn<(target: string | null) => Promise<PoolPrimaryOutcome>>()
    .mockResolvedValueOnce({ ok: false, message: "That machine is a worker" })
    .mockResolvedValueOnce({ ok: true, primarySet: "laptop" })
    .mockResolvedValueOnce({ ok: true, primarySet: null });
  render({ machine: "laptop", primary: "studio", answering: "laptop" }, onSet);
  await press("Choose the primary computer");
  expect([...container.querySelectorAll('[role="radio"]')].map((r) => [r.textContent, r.getAttribute("aria-checked")])).toEqual([
    ["Auto (the main bot's computer)", "true"],
    ["Laptop (this computer)", "false"],
    ["Studio (asleep or offline)", "false"],
  ]);
  await press("Laptop (this computer)");
  expect(container.textContent).toContain("Make Laptop the primary computer?");
  await press("Switch");
  expect(onSet).toHaveBeenLastCalledWith("laptop");
  expect(container.textContent).toContain("Could not switch the primary computer: That machine is a worker");
  await press("Try again");
  expect(container.textContent).toContain("Laptop is now the primary computer.");
  await press("Switch back to Auto");
  expect(onSet).toHaveBeenLastCalledWith(null);
  expect(container.textContent).toContain("The primary computer is back on Auto.");
  expect(onSet).toHaveBeenCalledTimes(3);
});

it("Auto asks before it sends null, Cancel sends nothing, and another client's change ends a stale done state", async () => {
  const onSet = vi.fn<(target: string | null) => Promise<PoolPrimaryOutcome>>().mockResolvedValue({ ok: true, primarySet: null });
  render({ machine: "studio", primarySet: "studio", primary: "studio", answering: "studio" }, onSet);
  await press("Choose the primary computer");
  await press("Auto (the main bot's computer)");
  expect(container.textContent).toContain("Go back to Auto?");
  await press("Cancel");
  expect(onSet).not.toHaveBeenCalled();
  await press("Choose the primary computer");
  await press("Auto (the main bot's computer)");
  await press("Switch");
  expect(onSet).toHaveBeenCalledWith(null);
  expect(container.textContent).toContain("The primary computer is back on Auto.");
  // Another client names the laptop: the card shows the status, not this phone's old answer.
  render({ machine: "studio", primarySet: "laptop", primary: "laptop", answering: "laptop" }, onSet);
  expect(container.textContent).not.toContain("The primary computer is back on Auto.");
  expect(rows()).toEqual([["desktopcomputer", "Laptop", "Primary computer · Answering now"]]);
  render({ machine: "studio", primarySet: "studio", primary: "studio", answering: "studio" }, onSet);
  expect(container.textContent).not.toContain("The primary computer is back on Auto.");
});

it("clears feedback when status acknowledges the pick then returns to its original value", async () => {
  const onSet = vi.fn<(target: string | null) => Promise<PoolPrimaryOutcome>>().mockResolvedValue({ ok: true, primarySet: null });
  render({ machine: "studio", primarySet: "studio", primary: "studio", answering: "studio" }, onSet);
  await press("Choose the primary computer");
  await press("Auto (the main bot's computer)");
  await press("Switch");
  render({ machine: "studio", primary: "studio", answering: "studio" }, onSet);
  expect(container.textContent).toContain("The primary computer is back on Auto.");
  render({ machine: "studio", primarySet: "studio", primary: "studio", answering: "studio" }, onSet);
  expect(container.textContent).not.toContain("The primary computer is back on Auto.");
});
