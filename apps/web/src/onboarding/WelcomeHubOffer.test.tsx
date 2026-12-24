// @vitest-environment jsdom
// The welcome of a computer that joined others offers it the Hub, once, and never in the way of going on (issue #7089).
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { accountHost, hostClient, liveAccount, machine, mount, NOW_MS, resetRecoveryStores, signedInAccount, tick, type AccountHost } from "../test/accountRecoveryKit.tsx";
import { WelcomeMachines } from "./WelcomeMachines.tsx";

vi.mock("../fleet/useAddMachine.tsx", () => ({ useAddMachine: () => ({ available: false, open: () => {}, dialog: null }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let ui: ReturnType<typeof mount>;
const next = vi.fn();

beforeEach(() => {
  vi.useFakeTimers({ now: NOW_MS });
  localStorage.clear();
  setWebLocaleForTest("en");
  next.mockReset();
});
afterEach(async () => {
  ui.unmount();
  await resetRecoveryStores();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const status = (phase: string | null, extra: object = {}) => ({
  active: phase === "armed", phase, targetNodeId: "new", currentHubNodeId: "old", replacingNodeId: null, canRetirePrevious: false, error: null, ...extra,
});
const fleetOf = (hub: string): FleetSnapshot => ({ machines: [machine("new", "New Mac", false), machine("old", "Old Mac")], home: { nodeId: hub, voterCount: 1 } });

async function show(fleet: FleetSnapshot, routes: AccountHost["routes"]) {
  const host = accountHost(routes);
  liveAccount(host, signedInAccount());
  const { client, fake } = hostClient(fleet);
  ui = mount(<WelcomeMachines tailscale="running" machines={2} onContinue={next} />, client, fake);
  await tick();
  return host;
}

it("moves the Hub here on request and shows how it goes", async () => {
  const host = await show(fleetOf("old"), {
    "replace-device/status": () => [200, status(null)],
    "replace-device/arm": () => [200, status("enrolling_hub", { active: true, replacingNodeId: "old" })],
  });
  expect(ui.find("[data-welcome-hub-offer]")?.textContent).toContain("Old Mac");
  await ui.click("[data-welcome-move-hub]");
  expect(host.to("replace-device/arm")).toEqual([{ preferMakeHub: true, replacingNodeId: "old", expectedPreviousHubNodeId: "old" }]);
  expect(ui.find("[data-welcome-hub-offer]")).toBeNull();
  expect(ui.find('[data-replace-progress="enrolling_hub"]')).not.toBeNull();
  const go = [...ui.container.querySelectorAll("button")].find((b) => b.textContent === "Continue");
  go?.click();
  expect(next, "the move goes on without the welcome").toHaveBeenCalledOnce();
});

it("says why the move did not start", async () => {
  await show(fleetOf("old"), { "replace-device/status": () => [200, status(null)], "replace-device/arm": () => [500, { error: "not_saved", message: "The request could not be saved." }] });
  await ui.click("[data-welcome-move-hub]");
  expect(ui.find('[data-welcome-hub-offer] [role="alert"]')?.textContent).toContain("could not be saved");
});

it("offers nothing when the Hub is here or the host has no such move", async () => {
  await show(fleetOf("new"), { "replace-device/status": () => [200, status(null)] });
  expect(ui.find("[data-welcome-hub-offer]")).toBeNull();
  ui.unmount();
  await resetRecoveryStores();
  await show(fleetOf("old"), {});
  expect(ui.find("[data-welcome-hub-offer]")).toBeNull();
});
