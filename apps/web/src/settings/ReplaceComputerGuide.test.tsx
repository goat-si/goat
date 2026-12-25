// @vitest-environment jsdom
// The guide on the old computer (issue #7089): connect the new one, move the Hub, sign out here, in that order.
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AccountJoinDock } from "../onboarding/AccountJoinDock.tsx";
import type { HostStatus } from "../host/hostStatus.ts";
import { accountHost, FINGERPRINT, hostClient, hubStatus, INVITE, liveAccount, machine, mount, NOW_MS, resetRecoveryStores, signedInAccount, tick } from "../test/accountRecoveryKit.tsx";
import { AccountSettingsMain } from "./AccountSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let ui: ReturnType<typeof mount>;
const homeMoves: unknown[] = [];
let answerMove: () => Response;

beforeEach(() => {
  vi.useFakeTimers({ now: NOW_MS });
  localStorage.clear();
  setWebLocaleForTest("en");
  homeMoves.length = 0;
  answerMove = () => new Response(JSON.stringify({ homeNodeId: "new", handoverPending: true }));
  (window as unknown as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:4193/ws", token: "tok" };
  vi.stubGlobal("fetch", vi.fn(async (_url: unknown, init?: RequestInit) => {
    homeMoves.push(JSON.parse(String(init?.body)));
    return answerMove();
  }));
});
afterEach(async () => {
  ui.unmount();
  delete (window as unknown as { goat2Host?: unknown }).goat2Host;
  await resetRecoveryStores();
  setWebLocaleForTest(null);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const HERE = machine("old", "Old Mac", false);
const NEW = machine("new", "New Mac");
const THIRD = machine("third", "Studio");
/** voters: who votes on the control record; a target has to be named switchable by the host. */
const fleetOf = (hub: string, voters: string[], ...machines: FleetSnapshot["machines"]): FleetSnapshot => ({
  machines,
  home: { nodeId: hub, voterCount: voters.length, voterNodeIds: voters, healthy: true },
  controlPlane: { state: "healthy", homeNodeId: hub, voterNodeIds: voters, switchableNodeIds: machines.map((m) => m.status.machine.nodeId).filter((id) => id !== hub) },
});

async function openGuide(fleet: FleetSnapshot, status: HostStatus) {
  const host = accountHost({ logout: () => [200, { authenticated: false }] });
  liveAccount(host, signedInAccount());
  const { client, fake, report } = hostClient(fleet, status);
  vi.spyOn(client, "machineInviteCreate").mockResolvedValue({ ok: true, value: { token: INVITE, relay: "https://relay.example", expiresAt: new Date(NOW_MS + 600_000).toISOString() } });
  const answerJoin = vi.spyOn(client, "accountJoinAnswer");
  ui = mount(<><AccountSettingsMain cloudAuthEnabled /><AccountJoinDock /></>, client, fake);
  await tick();
  await ui.click("[data-account-replace-computer]");
  return { host, report, answerJoin };
}
const step = (id: string) => ui.find('[data-guide-step="' + id + '"]')?.dataset.state;
const signOut = () => ui.find("[data-guide-sign-out]");

it("leads from connecting over the Hub to signing out, and calls nothing safe before it is", async () => {
  vi.spyOn(window, "confirm").mockReturnValue(true);
  const { host, report } = await openGuide(fleetOf("old", ["old"], HERE), hubStatus("old"));
  expect([step("connect"), step("hub"), step("sign-out")]).toEqual(["current", "next", "next"]);
  expect(ui.find("[data-replace-wizard-token]")).not.toBeNull();

  await report(fleetOf("old", ["old"], HERE, NEW));
  expect(ui.find("[data-guide-target]")?.textContent).toContain("New Mac");
  expect(ui.find("[data-replace-wizard-token]"), "the code did its work").toBeNull();
  expect(step("hub")).toBe("current");
  expect(signOut()).toBeNull();

  await ui.click("[data-guide-move-hub]");
  expect(homeMoves).toEqual([{ nodeId: "new", confirmSwitch: true }]);
  expect(ui.find("[data-guide-asked]")).not.toBeNull();

  // Accepted: the record already names the new computer, but nothing runs there yet.
  await report(fleetOf("new", ["new"], HERE, NEW), hubStatus(null));
  expect(ui.find('[data-guide-hub="moving"]')).not.toBeNull();
  expect(signOut()).toBeNull();

  await report(fleetOf("new", ["new"], HERE, NEW), hubStatus("new"));
  expect(ui.find('[data-guide-hub="target"]')?.textContent).toContain("New Mac");
  expect(ui.find("[data-guide-keep]"), "that advice is over").toBeNull();
  await ui.click("[data-guide-sign-out]");
  expect(host.to("logout")).toHaveLength(1);
});

it("offers the move again when it was called off", async () => {
  const { report } = await openGuide(fleetOf("old", ["old"], HERE, NEW), hubStatus("old"));
  await ui.click("[data-guide-move-hub]");
  await report(fleetOf("old", ["old"], HERE, NEW), hubStatus(null));
  expect(ui.find("[data-guide-move-hub]")).toBeNull();
  await report(fleetOf("old", ["old"], HERE, NEW), hubStatus("old"));
  expect(ui.find("[data-guide-move-hub]")).not.toBeNull();
  answerMove = () => new Response(JSON.stringify({ status: "error", error: { message: "The copy is not ready." } }), { status: 409 });
  await ui.click("[data-guide-move-hub]");
  expect(ui.find("[data-guide-move-error]")).not.toBeNull();
});

it("goes on with a computer that was connected before the guide opened", async () => {
  await openGuide(fleetOf("old", ["old"], HERE, NEW), hubStatus("old"));
  expect(ui.find("[data-guide-target]")?.getAttribute("data-guide-target")).toBe("new");
  expect(ui.find("[data-guide-move-hub]")).not.toBeNull();
  expect(ui.find("[data-replace-wizard-token]"), "another one can still be connected").not.toBeNull();
});

it("ticks off a computer that was connected before once the Hub is moved to it", async () => {
  const { report } = await openGuide(fleetOf("old", ["old"], HERE, NEW), hubStatus("old"));
  expect(step("connect")).toBe("current");
  await ui.click("[data-guide-move-hub]");
  expect([step("connect"), step("hub")]).toEqual(["done", "current"]);
  await report(fleetOf("new", ["new"], HERE, NEW), hubStatus("new"));
  expect([step("connect"), step("hub"), step("sign-out")]).toEqual(["done", "done", "current"]);
});

it("asks which computer it is when several are on, and keeps the answer over a close", async () => {
  await openGuide(fleetOf("old", ["old"], HERE, NEW, THIRD), hubStatus("old"));
  expect(ui.find("[data-guide-target]")).toBeNull();
  expect(ui.find("[data-guide-move-hub]")).toBeNull();
  const select = ui.find<HTMLSelectElement>("[data-guide-which]");
  if (!select) throw new Error("no choice");
  select.value = "third";
  select.dispatchEvent(new Event("change", { bubbles: true }));
  await tick();
  expect(ui.find("[data-guide-move-hub]")?.dataset.guideMoveHub).toBe("third");
  await ui.click("[data-replace-wizard-done]");
  await ui.click("[data-account-replace-computer]");
  expect(ui.find("[data-guide-target]")?.dataset.guideTarget).toBe("third");
});

it("does not switch to another computer when the chosen one goes off", async () => {
  const off = { ...NEW, status: { ...NEW.status, state: "offline" as const } };
  const { report } = await openGuide(fleetOf("old", ["old"], HERE, THIRD), hubStatus("old"));
  await report(fleetOf("old", ["old"], HERE, THIRD, NEW));
  expect(ui.find("[data-guide-target]")?.dataset.guideTarget).toBe("new");
  await report(fleetOf("old", ["old"], HERE, THIRD, off));
  expect(ui.find("[data-guide-target]")).toBeNull();
  expect(ui.find("[data-guide-away]")?.textContent).toContain("New Mac");
  expect(ui.find("[data-guide-move-hub]")).toBeNull();
});

it("does not call a computer new that was there before", async () => {
  await openGuide(fleetOf("new", ["new"], HERE, NEW), hubStatus("new"));
  expect(step("connect")).toBe("current");
  expect(ui.find("[data-guide-target]")?.textContent).toContain("already connected");
  expect(ui.find('[data-guide-step="sign-out"]')?.textContent).toContain("New Mac can go on without this computer");
});

it("ends for computers that share no Hub", async () => {
  await openGuide({ machines: [HERE, NEW] }, {} as HostStatus);
  expect(ui.find('[data-guide-hub="none"]')).not.toBeNull();
  expect(signOut()).not.toBeNull();
});

it("waits for the first Hub when the new computer has only just joined", async () => {
  const { report } = await openGuide({ machines: [HERE] }, {} as HostStatus);
  await report({ machines: [HERE, NEW] });
  expect(ui.find('[data-guide-step="connect"]')?.dataset.state).toBe("done");
  expect(ui.find('[data-guide-hub="unseen"]')).not.toBeNull();
  expect(signOut()).toBeNull();
});

it("leaves a Hub on a third computer alone", async () => {
  const { report } = await openGuide(fleetOf("third", ["third"], HERE, THIRD), hubStatus("third"));
  await report(fleetOf("third", ["third"], HERE, THIRD, NEW));
  expect(ui.find("[data-guide-target]")?.dataset.guideTarget).toBe("new");
  expect(ui.find('[data-guide-hub="third"]')?.textContent).toContain("Studio");
  expect(ui.find("[data-guide-move-hub]")).toBeNull();
  expect(signOut()).not.toBeNull();
});

it.each<[string, FleetSnapshot, HostStatus]>([
  ["the record would lose its majority", fleetOf("new", ["new", "old"], HERE, NEW), hubStatus("new")],
  ["the Hub does not answer", fleetOf("new", ["new"], HERE, NEW), hubStatus("new", "unavailable")],
  ["the majority counts on a computer that is off", fleetOf("new", ["new", "old", "third"], HERE, NEW), hubStatus("new")],
  ["the Hub runs on a computer that is off", fleetOf("third", ["third"], HERE, NEW), hubStatus("third")],
])("does not offer to sign out while %s", async (_why, fleet, status) => {
  await openGuide(fleet, status);
  expect(ui.find("[data-guide-target]")).not.toBeNull();
  expect(signOut()).toBeNull();
});

it("shows a request to connect inside the guide, once, and keeps an answer on its way over a close", async () => {
  const request = { id: "8D65 E213", fingerprint: FINGERPRINT, name: "New Mac", nodeId: "new", email: "owner@example.com", requestedAt: "2026-12-24T03:00:00Z", expiresAt: "2026-12-25T03:00:00Z" };
  const fleet = fleetOf("old", ["old"], HERE);
  const { report, answerJoin } = await openGuide(fleet, hubStatus("old"));
  answerJoin.mockReturnValue(new Promise(() => {}));
  await report(fleet, { ...hubStatus("old"), accountJoinApprovals: [request] } as HostStatus);
  expect(ui.container.querySelectorAll("[data-admission-request-id]")).toHaveLength(1);
  expect(ui.find("[data-recovery-dialog] [data-admission-request-id]")).not.toBeNull();
  await ui.click('[data-admission-action="allow"]');
  await ui.click("[data-replace-wizard-done]");
  expect(ui.find("[data-recovery-dialog]")).toBeNull();
  const buttons = [...ui.container.querySelectorAll<HTMLButtonElement>("[data-admission-request-id] [data-admission-action]")];
  expect(buttons.length).toBeGreaterThan(0);
  expect(buttons.every((b) => b.disabled), "answered, so not to be answered again").toBe(true);
  expect(answerJoin).toHaveBeenCalledOnce();
});

it("closes with Escape from inside a request", async () => {
  const request = { id: "8D65 E213", fingerprint: FINGERPRINT, name: "New Mac", nodeId: "new", email: null, requestedAt: "2026-12-24T03:00:00Z", expiresAt: "2026-12-25T03:00:00Z" };
  const fleet = fleetOf("old", ["old"], HERE);
  const { report } = await openGuide(fleet, hubStatus("old"));
  await report(fleet, { ...hubStatus("old"), accountJoinApprovals: [request] } as unknown as HostStatus);
  ui.find('[data-admission-action="allow"]')?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  await tick();
  expect(ui.find("[data-recovery-dialog]")).toBeNull();
  expect(ui.find("[data-admission-request-id]"), "back in its corner").not.toBeNull();
});

it.each<[string, FleetSnapshot, string]>([
  ["this computer's vote is needed", fleetOf("new", ["new", "old"], HERE, NEW), "record"],
  ["the record is not healthy and this computer has no vote", { ...fleetOf("new", ["new"], HERE, NEW), controlPlane: { ...fleetOf("new", ["new"], HERE, NEW).controlPlane, state: "reconnecting" } } as FleetSnapshot, "record-unhealthy"],
])("names the right reason before signing out when %s", async (_why, fleet, reason) => {
  await openGuide(fleet, hubStatus("new"));
  expect(signOut()).toBeNull();
  await ui.click("[data-replace-wizard-done]");
  await ui.click("[data-account-sign-out]");
  expect([...ui.container.querySelectorAll<HTMLElement>("[data-sign-out-reason]")].map((p) => p.dataset.signOutReason)).toEqual([reason]);
});
