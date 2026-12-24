// @vitest-environment jsdom
// The fleet reset from the account screens (issue #7089): nothing is confirmed for the person, a wait repeats the same
// request, and every end says what happened and how to go on.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { accountHost, liveAccount, mount, NOW_MS, resetRecoveryStores, signedInAccount, tick, waitingAccount, type AccountHost, type Answer } from "../test/accountRecoveryKit.tsx";
import { CloudAuthGate } from "./CloudAuthGate.tsx";
import { useCloudAccountStore } from "./cloudAccountClient.ts";
import { FleetResetDialog } from "./FleetResetDialog.tsx";
import { openFleetReset } from "./fleetResetStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const PAGE = "https://auth.trygoat.ai/device?code=AB-12";
const LOGIN = { deviceCode: "dev-1", userCode: "AB-12", verificationUri: PAGE, expiresInSec: 600, intent: "fleet_reset" };
const WAITING: Answer = [428, { error: "fleet_reset_waiting" }];
let ui: ReturnType<typeof mount>;
let opened: string[];

beforeEach(() => {
  vi.useFakeTimers({ now: NOW_MS });
  setWebLocaleForTest("en");
  opened = [];
  vi.spyOn(window, "open").mockImplementation(
    () => ({ closed: false, opener: null, close: vi.fn(), location: { replace: (url: string) => opened.push(url) } }) as unknown as Window,
  );
});
afterEach(async () => {
  ui.unmount();
  await resetRecoveryStores();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  vi.useRealTimers();
});

async function atConfirm(routes: AccountHost["routes"]) {
  const host = accountHost({ login: () => [200, LOGIN], "join/cancel": () => [200, {}], ...routes });
  liveAccount(host, waitingAccount());
  ui = mount(<FleetResetDialog rank={1} />);
  openFleetReset("google");
  await tick();
  await ui.click("[data-fleet-reset-start]");
  return host;
}

async function submitted(routes: AccountHost["routes"]) {
  const host = await atConfirm(routes);
  await ui.type("[data-fleet-reset-phrase]", "RESET FLEET");
  await ui.click("[data-fleet-reset-submit]");
  return host;
}

const errorShown = () => ui.find("[data-fleet-reset-error]")?.getAttribute("data-fleet-reset-error") ?? null;

describe("FleetResetDialog", () => {
  it("opens the confirmation page only and waits for the exact phrase", async () => {
    const host = await atConfirm({});
    expect(opened).toEqual([PAGE]);
    expect(ui.find("[data-fleet-reset-code]")?.textContent).toBe("AB-12");
    expect(document.activeElement).toBe(ui.find("[data-fleet-reset-phrase]"));
    const submit = () => ui.find<HTMLButtonElement>("[data-fleet-reset-submit]");
    expect(submit()?.disabled).toBe(true);
    await ui.type("[data-fleet-reset-phrase]", "reset fleet");
    expect(submit()?.disabled).toBe(true);
    expect(host.to("fleet/reset")).toHaveLength(0);
    expect(host.to("login/complete"), "the ordinary sign-in poll must not take this code").toHaveLength(0);
  });

  it("repeats the identical request while the host waits, then closes on success", async () => {
    const answers: Answer[] = [WAITING, WAITING, [200, signedInAccount()]];
    const host = await submitted({ "fleet/reset": () => answers.shift() ?? WAITING });
    expect(ui.find("[data-fleet-reset-waiting]")).not.toBeNull();
    expect(host.to("fleet/reset"), "no tight loop").toHaveLength(1);
    host.routes.status = () => [200, signedInAccount()];
    await tick(1000);
    await tick(1000);
    const sent = host.to("fleet/reset");
    expect(sent).toHaveLength(3);
    expect(sent[0]).toEqual({ provider: "google", deviceCode: "dev-1", loginUrl: "https://auth.trygoat.ai", expiresIn: 600, confirmPhrase: "RESET FLEET" });
    expect(sent[1]).toEqual(sent[0]);
    expect(sent[2]).toEqual(sent[0]);
    expect(ui.find("[data-recovery-dialog]")).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("tells the host to end the attempt on Cancel, and sends nothing more", async () => {
    const host = await submitted({ "fleet/reset": () => new Promise<Answer>(() => {}) });
    await ui.click("[data-fleet-reset-cancel]");
    expect(host.to("join/cancel")).toHaveLength(1);
    expect(ui.find("[data-recovery-dialog]")).toBeNull();
    await tick(5000);
    expect(host.to("fleet/reset")).toHaveLength(1);
  });

  it("says the outcome is unknown when that Cancel gets no answer", async () => {
    await submitted({ "fleet/reset": () => new Promise<Answer>(() => {}), "join/cancel": () => [503, { error: "pen_unavailable" }] });
    await ui.click("[data-fleet-reset-cancel]");
    expect(errorShown()).toBe("lost");
    expect(ui.find("[data-fleet-reset-restart]")).not.toBeNull();
  });

  it("asks for a recovery code and keeps the sign-in and the phrase", async () => {
    const answers: Answer[] = [[403, { error: "recovery_code_required" }], [403, { error: "invalid_recovery_code" }], WAITING];
    const host = await submitted({ "fleet/reset": () => answers.shift() ?? WAITING });
    expect(errorShown()).toBe("recoveryNeeded");
    expect(ui.find<HTMLInputElement>("[data-fleet-reset-phrase]")?.value).toBe("RESET FLEET");
    expect(document.activeElement).toBe(ui.find("[data-fleet-reset-recovery]"));
    expect(ui.find<HTMLButtonElement>("[data-fleet-reset-submit]")?.disabled).toBe(true);
    await ui.type("[data-fleet-reset-recovery]", " code-1 ");
    await ui.click("[data-fleet-reset-submit]");
    expect(host.to("fleet/reset")[1]).toMatchObject({ deviceCode: "dev-1", recoveryCode: "code-1" });
    expect(errorShown()).toBe("recoveryWrong");
    expect(host.to("login")).toHaveLength(1);
  });

  it("lets the host answer once more at the end of the code, then calls it expired", async () => {
    const host = await submitted({ "fleet/reset": () => WAITING });
    vi.setSystemTime(NOW_MS + 601_000);
    await tick(1000);
    expect(host.to("fleet/reset")).toHaveLength(2);
    expect(errorShown()).toBe("expired");
    await ui.click("[data-fleet-reset-restart]");
    expect(host.to("login")).toHaveLength(2);
    expect(errorShown()).toBeNull();
  });

  it("finishes a pending bind once by itself, then offers a new sign-in", async () => {
    const host = await submitted({ "fleet/reset": () => [409, { error: "fleet_reset_bind_pending" }] });
    expect(errorShown()).toBeNull();
    await tick(1000);
    expect(host.to("fleet/reset")).toHaveLength(2);
    expect(errorShown()).toBe("bind");
    expect(ui.find("[data-fleet-reset-restart]")?.textContent).toBe("Sign in again to finish");
  });

  it.each([
    [409, "fleet_reset_blocked", "blocked", "[data-fleet-reset-submit]"],
    [409, "fleet_reset_sign_in", "usedUp", "[data-fleet-reset-restart]"],
    [429, "fleet_reset_rate_limited", "rate", "[data-fleet-reset-submit]"],
    [502, "fleet_reset_answer_lost", "lost", "[data-fleet-reset-restart]"],
    [501, "fleet_reset_unsupported", "unsupported", 'a[href*="trygoat.ai"]'],
    [500, "whatever", "generic", "[data-fleet-reset-restart]"],
    // What the host answers when the code ran out, and when the person declined on the page.
    [410, "code_expired", "expired", "[data-fleet-reset-restart]"],
    [502, "pen_request_refused", "usedUp", "[data-fleet-reset-restart]"],
    [409, "reset_applied_sign_in_again", "applied", "[data-fleet-reset-sign-in]"],
  ] as const)("answers %i %s with a way on", async (code, error, shown, next) => {
    await submitted({ "fleet/reset": () => [code, { error }] });
    await tick(1000);
    await tick(1000);
    expect(errorShown()).toBe(shown);
    expect(ui.find(next)).not.toBeNull();
  });

  it("finishes a reset that left this computer unregistered with an ordinary sign-in", async () => {
    const host = await submitted({ "fleet/reset": () => [409, { error: "reset_applied_sign_in_again" }] });
    expect(ui.text()).toContain("your old computers are disconnected");
    expect(ui.find("[data-fleet-reset-restart]"), "a second reset sign-in ends the same way").toBeNull();
    await ui.click("[data-fleet-reset-sign-in]");
    expect(ui.find("[data-recovery-dialog]")).toBeNull();
    const logins = host.to("login") as ReadonlyArray<{ intent?: string }>;
    expect(logins).toHaveLength(2);
    expect(logins[1]?.intent).not.toBe("fleet_reset");
  });

  it("keeps the confirmation through a short loss of the login service", async () => {
    const answers: Answer[] = [[502, { error: "pen_request_refused" }], WAITING];
    const host = await submitted({ "fleet/reset": () => answers.shift() ?? WAITING });
    await tick(1000);
    expect(host.to("fleet/reset")).toHaveLength(2);
    expect(errorShown()).toBeNull();
    expect(ui.find("[data-fleet-reset-waiting]")).not.toBeNull();
  });

  it("does not say that nothing changed after an answer was lost", async () => {
    const host = await submitted({ "fleet/reset": () => [502, { error: "fleet_reset_answer_lost" }] });
    host.routes.login = () => [503, { error: "pen_unavailable" }];
    await ui.click("[data-fleet-reset-restart]");
    expect(errorShown()).toBe("lost");
    expect(ui.text()).not.toContain("Nothing changed");
  });

  it("does not say so either when a pending bind is then blocked, and keeps the confirmation", async () => {
    const answers: Answer[] = [[409, { error: "fleet_reset_bind_pending" }], [409, { error: "fleet_reset_blocked" }]];
    await submitted({ "fleet/reset": () => answers.shift() ?? WAITING });
    await tick(1000);
    expect(errorShown()).toBe("blockedUnsure");
    expect(ui.text()).not.toContain("Nothing changed");
    expect(ui.find("[data-fleet-reset-submit]")).not.toBeNull();
  });

  it("shows no empty form when the host cannot start another one", async () => {
    const host = await submitted({ "fleet/reset": () => [410, { error: "code_expired" }] });
    host.routes.login = () => [501, { error: "fleet_reset_unsupported" }];
    await ui.click("[data-fleet-reset-restart]");
    expect(errorShown()).toBe("unsupported");
    expect(ui.find("[data-fleet-reset-phrase]")).toBeNull();
    expect(ui.find("[data-fleet-reset-open-page]")).toBeNull();
  });

  it("does not offer the spent code when a new confirmation cannot start", async () => {
    const host = await submitted({ "fleet/reset": () => [410, { error: "code_expired" }] });
    host.routes.login = () => [503, { error: "pen_unavailable" }];
    await ui.click("[data-fleet-reset-restart]");
    expect(errorShown()).toBe("start");
    expect(ui.find("[data-fleet-reset-submit]")).toBeNull();
    expect(ui.find<HTMLButtonElement>("[data-fleet-reset-restart]")?.disabled).toBe(false);
  });

  it("moves the focus along with the steps, and Escape works from the page too", async () => {
    await submitted({ "fleet/reset": () => WAITING });
    expect(document.activeElement).toBe(ui.find("[data-fleet-reset-waiting]"));
    (document.activeElement as HTMLElement).blur();
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await tick();
    expect(ui.find("[data-recovery-dialog]")).toBeNull();
  });

  it("withdraws an armed replacement first, and does not reset when that fails", async () => {
    const armed = { active: true, phase: "armed", targetNodeId: "new", currentHubNodeId: null, replacingNodeId: null, canRetirePrevious: false, error: null };
    const host = await submitted({
      "replace-device/status": () => [200, armed],
      "replace-device/cancel": () => [500, { error: "not_saved" }],
      "fleet/reset": () => WAITING,
    });
    expect(host.to("fleet/reset")).toHaveLength(0);
    expect(errorShown()).toBe("blocked");
    host.routes["replace-device/cancel"] = () => [200, { ...armed, active: false, phase: "cancelled" }];
    await ui.click("[data-fleet-reset-submit]");
    expect(host.calls.filter((c) => /reset|cancel/.test(c.path)).map((c) => c.path)).toEqual(["replace-device/cancel", "replace-device/cancel", "fleet/reset"]);
  });

  it("stays open while the reset itself ends the join behind it, drawn once", async () => {
    const host = accountHost({ login: () => [200, LOGIN], "fleet/reset": () => new Promise<Answer>(() => {}) });
    liveAccount(host, waitingAccount());
    function Screens() {
      return <>{useCloudAccountStore((s) => s.phase) ? <CloudAuthGate forceVisible /> : null}<FleetResetDialog rank={1} /></>;
    }
    ui = mount(<Screens />);
    openFleetReset("google");
    await tick();
    expect(ui.container.querySelectorAll('[data-recovery-dialog="fleet-reset"]')).toHaveLength(1);
    expect(ui.find("[data-cloud-auth-gate] [data-recovery-dialog]"), "outside the gate's focus trap").toBeNull();
    await ui.click("[data-fleet-reset-start]");
    await ui.type("[data-fleet-reset-phrase]", "RESET FLEET");
    await ui.click("[data-fleet-reset-submit]");
    const { meshJoin: _gone, ...anonymous } = waitingAccount();
    host.routes.status = () => [200, anonymous];
    await tick(2500);
    expect(ui.find("[data-auth-gate-mesh-join]")).toBeNull();
    expect(ui.find("[data-fleet-reset-waiting]")).not.toBeNull();
    expect(host.to("fleet/reset")).toHaveLength(1);
  });
});
