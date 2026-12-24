// @vitest-environment jsdom
// The host contract of the account recovery routes, and what an older host leaves out (issue #7089).
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { accountHost, FINGERPRINT, liveAccount, mount, NOW_MS, resetRecoveryStores, signedInAccount, tick } from "../test/accountRecoveryKit.tsx";
import { parseCloudAccountStatus, parseMeshJoinInfo } from "./cloudAccountCodec.ts";
import { clearDeniedJoin, fetchDeniedJoins, sameDeniedComputer, startFleetResetLogin } from "./cloudAccountRecoveryApi.ts";
import {
  armDeviceReplacement,
  cancelDeviceReplacement,
  isReplaceRunning,
  refreshDeviceReplacement,
  useDeviceReplacement,
  withdrawDeviceReplacement,
} from "./deviceReplacementStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const CONFIG = { baseUrl: "http://127.0.0.1:4193", token: "tok" };
const status = (phase: string | null, extra: object = {}) => ({
  active: phase === "armed", phase, targetNodeId: "new", currentHubNodeId: "old", replacingNodeId: null, canRetirePrevious: false, error: null, ...extra,
});

beforeEach(() => vi.useFakeTimers({ now: NOW_MS }));
afterEach(async () => {
  await resetRecoveryStores();
  vi.useRealTimers();
});

describe("account status fields of a newer host", () => {
  it("adds nothing for an older host", () => {
    const join = parseMeshJoinInfo({ state: "waiting_for_online_member" });
    expect(Object.keys(join ?? {})).not.toEqual(expect.arrayContaining(["listedHostCount"]));
    for (const key of ["listedHostCount", "refusalCode", "deniedUntilMs", "fleetResetSupported"]) expect(join).not.toHaveProperty(key);
    expect(parseCloudAccountStatus({ status: "anonymous" })).not.toHaveProperty("fleetResetDisplaced");
  });

  it("reads them, and an unknown refusal as other", () => {
    expect(parseMeshJoinInfo({ state: "refused", refusalCode: "denied_by_member", deniedUntilMs: 9, listedHostCount: 0, fleetResetSupported: true })).toMatchObject({
      refusalCode: "denied_by_member", deniedUntilMs: 9, listedHostCount: 0, fleetResetSupported: true,
    });
    expect(parseMeshJoinInfo({ state: "refused", refusalCode: "from_the_future" })?.refusalCode).toBe("other");
    expect(parseCloudAccountStatus({ fleetResetDisplaced: { displacedAtMs: 5 } })?.fleetResetDisplaced).toEqual({ displacedAtMs: 5, actorNodeName: "" });
    expect(parseCloudAccountStatus({ fleetResetDisplaced: { actorNodeName: "x" } })).not.toHaveProperty("fleetResetDisplaced");
  });
});

describe("denied computers", () => {
  it("skips malformed entries and clears by the full fingerprint", async () => {
    const host = accountHost({
      denied: () => [200, { denied: [{ id: "8D65 E213", fingerprint: FINGERPRINT, name: "", deniedUntilMs: 7, strikes: 2 }, { id: "x" }, null] }],
      "denied/clear": () => [200, { cleared: true }],
    });
    const list = await fetchDeniedJoins(CONFIG, host.fetchImpl);
    expect(list).toEqual([{ id: "8D65 E213", fingerprint: FINGERPRINT, name: "", deniedUntilMs: 7, strikes: 2 }]);
    await clearDeniedJoin(CONFIG, { id: "8D65 E213", fingerprint: FINGERPRINT }, host.fetchImpl);
    await clearDeniedJoin(CONFIG, { id: "8D65 E213", fingerprint: "8D65 E213" }, host.fetchImpl);
    expect(host.to("denied/clear")).toEqual([{ id: FINGERPRINT }, { id: "8D65 E213" }]);
  });

  it("tells computers with the same short id apart", () => {
    const other = FINGERPRINT.replace("487D", "487E");
    expect(sameDeniedComputer({ id: "8D65 E213", fingerprint: FINGERPRINT }, { id: "8D65 E213", fingerprint: other })).toBe(false);
    expect(sameDeniedComputer({ id: "8D65 E213", fingerprint: FINGERPRINT.toLowerCase() }, { id: "x", fingerprint: FINGERPRINT })).toBe(true);
  });
});

describe("the sign-in of a fleet reset", () => {
  const start = { deviceCode: "dev", userCode: "AB-12", verificationUri: "https://auth.trygoat.ai/device?code=AB-12", expiresInSec: 600 };

  it("names the intent and no local callback", async () => {
    const host = accountHost({ login: () => [200, { ...start, intent: "fleet_reset" }] });
    await startFleetResetLogin(CONFIG, "github", "https://auth.trygoat.ai", host.fetchImpl);
    expect(host.to("login")).toEqual([{ provider: "github", intent: "fleet_reset", loginUrl: "https://auth.trygoat.ai" }]);
  });

  it("refuses an answer that is an ordinary sign-in", async () => {
    for (const extra of [{ directOAuthUrl: "https://auth.trygoat.ai/v1/oauth/google/start" }, { intent: "login" }]) {
      const host = accountHost({ login: () => [200, { ...start, ...extra }] });
      await expect(startFleetResetLogin(CONFIG, "google", undefined, host.fetchImpl)).rejects.toMatchObject({ code: "fleet_reset_unsupported" });
    }
  });
});

describe("arming and withdrawing a replacement", () => {
  it("sends a cancel only after the arm before it was answered", async () => {
    let answerArm: (() => void) | undefined;
    const host = accountHost({
      "replace-device/arm": () => new Promise((resolve) => { answerArm = () => resolve([200, status("armed")]); }),
      "replace-device/cancel": () => [200, status("cancelled")],
    });
    liveAccount(host, signedInAccount());
    const armed = armDeviceReplacement({ preferMakeHub: true });
    const cancelled = cancelDeviceReplacement();
    await tick();
    expect(host.calls.map((c) => c.path)).toEqual(["replace-device/arm"]);
    answerArm?.();
    expect(await armed).toBe(true);
    expect(await cancelled).toBe(true);
    expect(host.calls.map((c) => c.path)).toEqual(["replace-device/arm", "replace-device/cancel"]);
    host.routes["replace-device/status"] = () => [200, status("cancelled")];
    expect(isReplaceRunning(await refreshDeviceReplacement())).toBe(false);
  });

  it("keeps an answer of the host before from the one connected since", async () => {
    let answerArm: (() => void) | undefined;
    const before = accountHost({ "replace-device/arm": () => new Promise((resolve) => { answerArm = () => resolve([200, status("armed")]); }) });
    liveAccount(before, signedInAccount());
    const armed = armDeviceReplacement({ preferMakeHub: true });
    await tick();
    const since = accountHost({ "replace-device/status": () => [200, status(null)] });
    liveAccount(since, signedInAccount());
    expect((await refreshDeviceReplacement())?.phase).toBeNull();
    answerArm?.();
    expect(await armed).toBe(false);
    expect(await withdrawDeviceReplacement(), "nothing is armed on this host").toBe(true);
    expect(since.to("replace-device/cancel")).toHaveLength(0);
  });

  it("takes the status of the host before off the screen, also when the next one does not answer", async () => {
    liveAccount(accountHost({ "replace-device/status": () => [200, status("completed")] }), signedInAccount());
    const Phase = () => "phase: " + (useDeviceReplacement().status?.phase ?? "none");
    const ui = mount(createElement(Phase));
    await tick();
    expect(ui.text()).toBe("phase: completed");
    liveAccount(accountHost({ "replace-device/status": () => [503, { error: "not_ready" }] }), signedInAccount());
    await act(async () => void (await refreshDeviceReplacement()));
    expect(ui.text()).toBe("phase: none");
    ui.unmount();
  });

  it("counts an older host as withdrawn and an unreachable one as not", async () => {
    const old = accountHost({});
    liveAccount(old, signedInAccount());
    expect(await withdrawDeviceReplacement()).toBe(true);
    await resetRecoveryStores();
    const down = accountHost({ "replace-device/cancel": () => [503, { error: "not_ready" }] });
    liveAccount(down, signedInAccount());
    expect(await withdrawDeviceReplacement()).toBe(false);
  });
});
