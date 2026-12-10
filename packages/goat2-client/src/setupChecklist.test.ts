import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  deriveComputerUseSetupChecklist,
  deriveMacPermissionCause,
  derivePhoneUseSetupChecklist,
  readPermissionPromptOutcome,
  type PermissionPromptOutcome,
  type SetupChecklistTranslate,
} from "./setupChecklist.ts";

const t: SetupChecklistTranslate = (key, vars) => (vars ? `${key} ${JSON.stringify(vars)}` : key);
const perms = (fields: Record<string, unknown>) =>
  ({ platform: "macos", state: "permission_missing", checkedAt: 5, ...fields }) as unknown as ComputerUsePermissions;
const helperPerms = (accessibility: string, screenRecording: string) =>
  perms({
    accessibility,
    screenRecording,
    helperPath: "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app",
    grantee: { name: "GOAT 2 Computer Use (Nightly)", bundleId: "si.goat.desktop.nightly.computer-use" },
  });
const requested = (fields: Partial<Extract<PermissionPromptOutcome, { outcome: "requested" }>> = {}): PermissionPromptOutcome => ({
  outcome: "requested",
  bundleId: "si.goat.desktop.nightly.computer-use",
  helperPath: "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app",
  accessibility: false,
  screenRecording: false,
  otherCopies: [],
  ...fields,
});

describe("deriveComputerUseSetupChecklist (macOS)", () => {
  it("gives each missing grant one Allow action and counts only required rows", () => {
    const list = deriveComputerUseSetupChecklist(
      { platform: "macos", permissions: helperPerms("missing", "granted"), remote: false, waitingPane: null, lastPrompt: null },
      t,
    );
    expect(list.rows.map((r) => [r.id, r.status, r.action])).toEqual([
      ["helper", "ready", null],
      ["accessibility", "pending", "allow_accessibility"],
      ["screen_recording", "ready", null],
      ["escape_stop", "optional", "open_input_monitoring"],
    ]);
    expect([list.readyCount, list.requiredCount, list.complete]).toEqual([2, 3, false]);
  });

  it("is complete with the optional Escape row still optional", () => {
    const list = deriveComputerUseSetupChecklist(
      { platform: "macos", permissions: helperPerms("granted", "granted"), remote: false, waitingPane: null, lastPrompt: null },
      t,
    );
    expect(list.complete).toBe(true);
    expect(list.rows.find((r) => r.id === "escape_stop")?.status).toBe("optional");
  });

  it("shows a waiting row after Allow and keeps the reopen note on Screen Recording", () => {
    const list = deriveComputerUseSetupChecklist(
      { platform: "macos", permissions: helperPerms("granted", "missing"), remote: false, waitingPane: "screen-recording", lastPrompt: requested() },
      t,
    );
    const screen = list.rows.find((r) => r.id === "screen_recording");
    expect(screen?.status).toBe("waiting");
    expect(screen?.note).toBe("settings.computerUse.setup.screenRecording.reopenNote");
  });

  it("blocks the helper row for a standalone goat2-host and never offers local buttons for another machine", () => {
    const standalone = deriveComputerUseSetupChecklist(
      { platform: "macos", permissions: perms({ accessibility: "missing", screenRecording: "missing" }), remote: false, waitingPane: null, lastPrompt: { outcome: "no_helper", standaloneHost: true } },
      t,
    );
    expect(standalone.rows[0]).toMatchObject({ status: "blocked", detail: "settings.computerUse.setup.helper.standalone" });
    const remote = deriveComputerUseSetupChecklist(
      { platform: "macos", permissions: helperPerms("missing", "missing"), remote: true, waitingPane: null, lastPrompt: null },
      t,
    );
    expect(remote.rows.every((r) => r.action === null)).toBe(true);
  });

  it("maps Windows/Linux readiness items into rows", () => {
    const list = deriveComputerUseSetupChecklist(
      {
        platform: "linux",
        permissions: null,
        remote: false,
        waitingPane: null,
        lastPrompt: null,
        platformItems: [
          { id: "display_server", status: "ready", title: "Session", detail: "X11" },
          { id: "atspi", status: "action_needed", title: "AT-SPI", detail: "Turn on" },
          { id: "input", status: "limited", title: "Input", detail: "Foreground only" },
        ],
      },
      t,
    );
    expect(list.rows.map((r) => [r.id, r.status, r.optional])).toEqual([
      ["display_server", "ready", false],
      ["atspi", "pending", false],
      ["input", "optional", true],
    ]);
    expect(list.requiredCount).toBe(2);
  });
});

describe("deriveMacPermissionCause", () => {
  it("before Allow: the helper has no switch yet", () => {
    const cause = deriveMacPermissionCause(helperPerms("missing", "missing"), null, t);
    expect(cause?.kind).toBe("not_registered");
    expect(cause?.resetCommands).toEqual([
      "tccutil reset Accessibility si.goat.desktop.nightly.computer-use",
      "tccutil reset ScreenCapture si.goat.desktop.nightly.computer-use",
    ]);
  });

  it("after Allow, still off: a stale entry, or another copy when one exists", () => {
    expect(deriveMacPermissionCause(helperPerms("missing", "granted"), requested(), t)?.kind).toBe("stale_entry");
    const dup = deriveMacPermissionCause(
      helperPerms("missing", "granted"),
      requested({ otherCopies: ["/Users/x/.goat2/computer-use-helper/GOAT Computer Use.app"] }),
      t,
    );
    expect(dup?.kind).toBe("duplicate_copies");
    expect(dup?.otherCopies).toEqual(["/Users/x/.goat2/computer-use-helper/GOAT Computer Use.app"]);
  });

  it("names a standalone host or an unanswered helper, and is null when nothing is missing", () => {
    expect(deriveMacPermissionCause(perms({}), { outcome: "no_helper", standaloneHost: true }, t)?.kind).toBe("standalone_host");
    expect(deriveMacPermissionCause(perms({}), { outcome: "no_helper", standaloneHost: false }, t)?.kind).toBe("no_helper");
    expect(deriveMacPermissionCause(perms({}), { outcome: "helper_unreachable" }, t)?.kind).toBe("helper_unreachable");
    expect(deriveMacPermissionCause(helperPerms("granted", "granted"), null, t)).toBeNull();
  });
});

describe("stale Allow outcomes give way to live reads", () => {
  it("a helper that answers now clears an earlier no_helper or helper_unreachable", () => {
    const live = helperPerms("missing", "granted");
    for (const stale of [{ outcome: "no_helper", standaloneHost: false }, { outcome: "helper_unreachable" }] as const) {
      const list = deriveComputerUseSetupChecklist(
        { platform: "macos", permissions: live, remote: false, waitingPane: null, lastPrompt: stale },
        t,
      );
      expect(list.rows[0]?.status).toBe("ready");
      expect(deriveMacPermissionCause(live, stale, t)?.kind).toBe("not_registered");
    }
  });

  it("a blocked helper row offers Check again on this machine", () => {
    const list = deriveComputerUseSetupChecklist(
      { platform: "macos", permissions: perms({}), remote: false, waitingPane: null, lastPrompt: { outcome: "no_helper", standaloneHost: false } },
      t,
    );
    expect(list.rows[0]).toMatchObject({ status: "blocked", action: "check_again" });
  });

  it("grants turned on after Allow end the stale-entry diagnosis and its tccutil commands", () => {
    expect(deriveMacPermissionCause(helperPerms("granted", "granted"), requested({ accessibility: false }), t)).toBeNull();
  });
});

describe("readPermissionPromptOutcome", () => {
  it("accepts only well-formed answers", () => {
    expect(readPermissionPromptOutcome(requested())).toEqual(requested());
    expect(readPermissionPromptOutcome({ outcome: "requested", bundleId: "x" })).toEqual({ outcome: "host_unavailable" });
    expect(readPermissionPromptOutcome({ outcome: "unsupported" })).toEqual({ outcome: "unsupported" });
    expect(readPermissionPromptOutcome(undefined)).toEqual({ outcome: "host_unavailable" });
  });
});

describe("derivePhoneUseSetupChecklist", () => {
  const ready = {
    hostStatus: "ready",
    agentAccessEnabled: true,
    devices: [{ name: "iPhone 17 Pro", booted: true, physical: false }],
  };

  it("is complete from device state alone (no Computer Use input exists)", () => {
    const list = derivePhoneUseSetupChecklist({ deviceState: ready, phoneSkillDisabled: false }, t);
    expect(list.complete).toBe(true);
    expect(list.rows.map((r) => r.status)).toEqual(["ready", "ready", "ready"]);
    expect(JSON.stringify(list).toLowerCase()).not.toContain("computeruse");
  });

  it("offers one action per missing step", () => {
    const list = derivePhoneUseSetupChecklist(
      { deviceState: { hostStatus: "disabled", agentAccessEnabled: false, devices: [] }, phoneSkillDisabled: false },
      t,
    );
    expect(list.rows.map((r) => [r.id, r.status, r.action])).toEqual([
      ["runtime", "pending", "turn_on_device_support"],
      ["device", "pending", "check_again"],
      ["access", "pending", "allow_phone_use"],
    ]);
  });

  it("treats a turned-off phone-use skill as access off, and waits before the host answers", () => {
    const off = derivePhoneUseSetupChecklist({ deviceState: ready, phoneSkillDisabled: true }, t);
    expect(off.rows[2]).toMatchObject({ status: "pending", detail: "settings.devices.phoneSetup.access.skillOff" });
    const loading = derivePhoneUseSetupChecklist({ deviceState: null, phoneSkillDisabled: false }, t);
    expect(loading.rows.map((r) => r.status)).toEqual(["waiting", "waiting", "waiting"]);
  });
});

