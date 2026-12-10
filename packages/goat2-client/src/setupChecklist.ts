// Setup checklists for Settings > Computer use and Settings > Devices (Phone Use): one row per thing a
// person must have before agents can work there, each with one action. Pure view models shared by
// Web and Mobile: labels go through the caller's translate, so this file holds no catalog or DOM.
//
// Phone Use stands alone: its checklist never reads Computer Use settings, the desktop helper or
// macOS privacy grants.
import type { ComputerUsePermissions } from "@goat2/contracts-rs";
import type { ComputerUsePermissionsPayload, PlatformPreflightItem } from "./computerUsePermissions.ts";

/** Every catalog key the checklists read; Web's `webT` must accept each one. */
export type SetupChecklistTextKey =
  | "settings.computerUse.setup.helper.title"
  | "settings.computerUse.setup.helper.ready"
  | "settings.computerUse.setup.helper.appItself"
  | "settings.computerUse.setup.helper.checking"
  | "settings.computerUse.setup.helper.missing"
  | "settings.computerUse.setup.helper.standalone"
  | "settings.computerUse.setup.helper.unreachable"
  | "settings.computerUse.setup.accessibility.title"
  | "settings.computerUse.setup.accessibility.detail"
  | "settings.computerUse.setup.screenRecording.title"
  | "settings.computerUse.setup.screenRecording.detail"
  | "settings.computerUse.setup.screenRecording.reopenNote"
  | "settings.computerUse.setup.escape.title"
  | "settings.computerUse.setup.escape.detail"
  | "settings.computerUse.setup.cause.notRegistered"
  | "settings.computerUse.setup.cause.staleEntry"
  | "settings.computerUse.setup.cause.duplicateCopies"
  | "settings.computerUse.setup.cause.standaloneHost"
  | "settings.computerUse.setup.cause.noHelper"
  | "settings.computerUse.setup.cause.helperUnreachable"
  | "settings.devices.phoneSetup.runtime.title"
  | "settings.devices.phoneSetup.runtime.ready"
  | "settings.devices.phoneSetup.runtime.starting"
  | "settings.devices.phoneSetup.runtime.off"
  | "settings.devices.phoneSetup.runtime.failed"
  | "settings.devices.phoneSetup.device.title"
  | "settings.devices.phoneSetup.device.ready"
  | "settings.devices.phoneSetup.device.none"
  | "settings.devices.phoneSetup.access.title"
  | "settings.devices.phoneSetup.access.ready"
  | "settings.devices.phoneSetup.access.off"
  | "settings.devices.phoneSetup.access.skillOff";

export type SetupChecklistTranslate = (
  key: SetupChecklistTextKey,
  vars?: Readonly<Record<string, string | number>>,
) => string;

/** ready: done. pending: needs the row's action. waiting: asked, waiting for the person or the OS. blocked: cannot be fixed from this row. optional: never blocks completion. */
export type SetupRowStatus = "ready" | "pending" | "waiting" | "blocked" | "optional";

export type SetupRowAction =
  | "allow_accessibility"
  | "allow_screen_recording"
  | "open_input_monitoring"
  | "check_again"
  | "turn_on_device_support"
  | "allow_phone_use";

export interface SetupRow {
  readonly id: string;
  readonly status: SetupRowStatus;
  readonly title: string;
  readonly detail: string;
  /** One extra calm line under the detail (for example: quit and reopen after allowing). */
  readonly note?: string;
  readonly action: SetupRowAction | null;
  readonly optional: boolean;
}

export interface SetupChecklist {
  readonly rows: readonly SetupRow[];
  /** Required rows that are ready. */
  readonly readyCount: number;
  readonly requiredCount: number;
  /** Every required row is ready. */
  readonly complete: boolean;
}

function checklist(rows: readonly SetupRow[]): SetupChecklist {
  const required = rows.filter((row) => !row.optional);
  const readyCount = required.filter((row) => row.status === "ready").length;
  return { rows, readyCount, requiredCount: required.length, complete: readyCount === required.length };
}

/** What Settings' Allow got back from the helper's own prompt (the desktop bridge's answer). */
export type PermissionPromptOutcome =
  | {
      readonly outcome: "requested";
      readonly bundleId: string;
      readonly helperPath: string;
      readonly accessibility: boolean;
      readonly screenRecording: boolean;
      readonly otherCopies: readonly string[];
    }
  | { readonly outcome: "no_helper"; readonly standaloneHost: boolean }
  | { readonly outcome: "helper_unreachable" }
  | { readonly outcome: "unsupported" }
  | { readonly outcome: "host_unavailable" };

/** Checks an unknown desktop answer; anything malformed is host_unavailable. */
export function readPermissionPromptOutcome(raw: unknown): PermissionPromptOutcome {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return { outcome: "host_unavailable" };
  const r = raw as Record<string, unknown>;
  switch (r["outcome"]) {
    case "requested": {
      const copies = r["otherCopies"];
      if (
        typeof r["bundleId"] !== "string" ||
        typeof r["helperPath"] !== "string" ||
        typeof r["accessibility"] !== "boolean" ||
        typeof r["screenRecording"] !== "boolean" ||
        !Array.isArray(copies) ||
        !copies.every((c) => typeof c === "string")
      ) {
        return { outcome: "host_unavailable" };
      }
      return {
        outcome: "requested",
        bundleId: r["bundleId"],
        helperPath: r["helperPath"],
        accessibility: r["accessibility"],
        screenRecording: r["screenRecording"],
        otherCopies: copies as string[],
      };
    }
    case "no_helper":
      return typeof r["standaloneHost"] === "boolean"
        ? { outcome: "no_helper", standaloneHost: r["standaloneHost"] }
        : { outcome: "host_unavailable" };
    case "helper_unreachable":
    case "unsupported":
      return { outcome: r["outcome"] };
    default:
      return { outcome: "host_unavailable" };
  }
}

export type MacPermissionCauseKind =
  | "not_registered"
  | "stale_entry"
  | "duplicate_copies"
  | "standalone_host"
  | "no_helper"
  | "helper_unreachable";

export interface MacPermissionCause {
  readonly kind: MacPermissionCauseKind;
  /** One plain line naming the cause and the fix. */
  readonly line: string;
  /** `tccutil reset` commands for the helper GOAT 2 checks (copy only; never run for the person). */
  readonly resetCommands: readonly string[];
  /** Other copies of the helper app on this Mac. */
  readonly otherCopies: readonly string[];
}

function tccutilCommands(bundleId: string | null): readonly string[] {
  return bundleId
    ? [`tccutil reset Accessibility ${bundleId}`, `tccutil reset ScreenCapture ${bundleId}`]
    : [];
}

function trimmed(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function grantsMissing(permissions: ComputerUsePermissions | null): boolean {
  return permissions?.accessibility === "missing" || permissions?.screenRecording === "missing";
}

/** A live read shows a working helper (newer than any failed prompt). */
function liveHelperAnswers(permissions: ComputerUsePermissions | null): boolean {
  return (
    permissions !== null &&
    trimmed((permissions as ComputerUsePermissionsPayload).helperPath) !== null &&
    permissions.state !== "helper_unreachable" &&
    permissions.state !== "driver_unavailable"
  );
}

/**
 * The last Allow outcome, reconciled with the latest live read: a helper that answers now outweighs
 * an earlier no_helper or helper_unreachable, and live grants decide what is still missing.
 */
function reconcilePrompt(
  permissions: ComputerUsePermissions | null,
  lastPrompt: PermissionPromptOutcome | null,
): PermissionPromptOutcome | null {
  if ((lastPrompt?.outcome === "no_helper" || lastPrompt?.outcome === "helper_unreachable") && liveHelperAnswers(permissions)) {
    return null;
  }
  return lastPrompt;
}

/**
 * Why a macOS grant is still off, in one line: the helper has no switch yet (Allow adds it), the
 * switch is on for a stale entry or another copy, or GOAT 2 runs without its helper. Null when
 * nothing is missing.
 */
export function deriveMacPermissionCause(
  permissions: ComputerUsePermissions | null,
  rawPrompt: PermissionPromptOutcome | null,
  t: SetupChecklistTranslate,
): MacPermissionCause | null {
  const lastPrompt = reconcilePrompt(permissions, rawPrompt);
  const name = trimmed(permissions?.grantee?.name) ?? "GOAT 2 Computer Use";
  const bundleId =
    (lastPrompt?.outcome === "requested" ? lastPrompt.bundleId : null) ?? trimmed(permissions?.grantee?.bundleId);
  const otherCopies = lastPrompt?.outcome === "requested" ? lastPrompt.otherCopies : [];
  const make = (kind: MacPermissionCauseKind, line: string, withReset: boolean): MacPermissionCause => ({
    kind,
    line,
    resetCommands: withReset ? tccutilCommands(bundleId) : [],
    otherCopies,
  });
  if (lastPrompt?.outcome === "no_helper") {
    return lastPrompt.standaloneHost
      ? make("standalone_host", t("settings.computerUse.setup.cause.standaloneHost"), false)
      : make("no_helper", t("settings.computerUse.setup.cause.noHelper"), false);
  }
  if (lastPrompt?.outcome === "helper_unreachable" || permissions?.state === "helper_unreachable") {
    return make("helper_unreachable", t("settings.computerUse.setup.cause.helperUnreachable"), false);
  }
  // Live grants win once a read exists; the prompt's own flags count only before the first read.
  const stillMissing =
    permissions !== null
      ? grantsMissing(permissions)
      : lastPrompt?.outcome === "requested" && !(lastPrompt.accessibility && lastPrompt.screenRecording);
  if (!stillMissing) return null;
  if (lastPrompt?.outcome !== "requested") {
    return make("not_registered", t("settings.computerUse.setup.cause.notRegistered", { name }), true);
  }
  if (otherCopies.length > 0) {
    return make(
      "duplicate_copies",
      t("settings.computerUse.setup.cause.duplicateCopies", { name, path: lastPrompt.helperPath }),
      true,
    );
  }
  return make("stale_entry", t("settings.computerUse.setup.cause.staleEntry", { name }), true);
}

export type SetupPane = "accessibility" | "screen-recording";

export interface ComputerUseSetupInput {
  readonly platform: "macos" | "linux" | "windows" | "unknown";
  readonly permissions: ComputerUsePermissions | null;
  /** Another machine: rows stay read-only (grants happen at that machine's screen). */
  readonly remote: boolean;
  /** The pane whose Allow was clicked and is still waiting for the person. */
  readonly waitingPane: SetupPane | null;
  readonly lastPrompt: PermissionPromptOutcome | null;
  /** Windows/Linux readiness items (`derivePlatformReadinessChecklist`), already in the caller's language. */
  readonly platformItems?: readonly PlatformPreflightItem[];
}

function grantRow(
  id: string,
  grant: ComputerUsePermissions["accessibility"] | undefined,
  waiting: boolean,
  action: SetupRowAction,
  title: string,
  detail: string,
  remote: boolean,
  note?: string,
): SetupRow {
  const status: SetupRowStatus =
    grant === "granted" ? "ready" : waiting ? "waiting" : grant === "missing" ? "pending" : "waiting";
  const row: SetupRow = {
    id,
    status,
    title,
    detail,
    action: status === "ready" || remote ? null : action,
    optional: false,
  };
  return note && status !== "ready" ? { ...row, note } : row;
}

/** The Computer Use setup checklist for one machine. */
export function deriveComputerUseSetupChecklist(
  input: ComputerUseSetupInput,
  t: SetupChecklistTranslate,
): SetupChecklist {
  const { permissions, remote } = input;
  if (input.platform !== "macos") {
    const rows = (input.platformItems ?? []).map((item): SetupRow => ({
      id: item.id,
      status:
        item.status === "ready"
          ? "ready"
          : item.status === "action_needed"
            ? "pending"
            : item.status === "unavailable"
              ? "blocked"
              : item.status === "limited"
                ? "optional"
                : "waiting",
      title: item.title,
      detail: item.detail,
      action: item.status === "ready" || remote ? null : "check_again",
      optional: item.status === "limited",
    }));
    return checklist(rows);
  }
  const payload = permissions as ComputerUsePermissionsPayload | null;
  const helperPath = trimmed(payload?.helperPath);
  const name = trimmed(permissions?.grantee?.name) ?? "GOAT 2 Computer Use";
  const prompt = reconcilePrompt(permissions, input.lastPrompt);
  const helperRow: SetupRow = (() => {
    const base = { id: "helper", title: t("settings.computerUse.setup.helper.title"), optional: false };
    if (prompt?.outcome === "no_helper") {
      return {
        ...base,
        status: "blocked",
        detail: t(prompt.standaloneHost ? "settings.computerUse.setup.helper.standalone" : "settings.computerUse.setup.helper.missing"),
        action: remote ? null : "check_again",
      };
    }
    if (permissions === null) {
      return { ...base, status: "waiting", detail: t("settings.computerUse.setup.helper.checking"), action: null };
    }
    if (permissions.state === "helper_unreachable" || prompt?.outcome === "helper_unreachable") {
      return {
        ...base,
        status: "blocked",
        detail: t("settings.computerUse.setup.helper.unreachable"),
        action: remote ? null : "check_again",
      };
    }
    if (permissions.state === "driver_unavailable") {
      return { ...base, status: "blocked", detail: t("settings.computerUse.setup.helper.missing"), action: null };
    }
    return {
      ...base,
      status: "ready",
      detail: helperPath
        ? t("settings.computerUse.setup.helper.ready", { name })
        : t("settings.computerUse.setup.helper.appItself", { name }),
      action: null,
    };
  })();
  const rows: SetupRow[] = [
    helperRow,
    grantRow(
      "accessibility",
      permissions?.accessibility,
      input.waitingPane === "accessibility",
      "allow_accessibility",
      t("settings.computerUse.setup.accessibility.title"),
      t("settings.computerUse.setup.accessibility.detail"),
      remote,
    ),
    grantRow(
      "screen_recording",
      permissions?.screenRecording,
      input.waitingPane === "screen-recording",
      "allow_screen_recording",
      t("settings.computerUse.setup.screenRecording.title"),
      t("settings.computerUse.setup.screenRecording.detail"),
      remote,
      t("settings.computerUse.setup.screenRecording.reopenNote"),
    ),
    {
      id: "escape_stop",
      status: "optional",
      title: t("settings.computerUse.setup.escape.title"),
      detail: t("settings.computerUse.setup.escape.detail"),
      action: remote ? null : "open_input_monitoring",
      optional: true,
    },
  ];
  return checklist(rows);
}

/** The fields of the host's device state (`DeviceServiceState`) the Phone Use checklist reads. */
export interface PhoneSetupDeviceState {
  readonly hostStatus: string;
  readonly agentAccessEnabled: boolean;
  readonly devices: ReadonlyArray<{ readonly name: string; readonly booted: boolean; readonly physical: boolean }>;
}

export interface PhoneUseSetupInput {
  /** Null until the host answered. */
  readonly deviceState: PhoneSetupDeviceState | null;
  /** The phone-use built-in skill is turned off in Settings > Skills. */
  readonly phoneSkillDisabled: boolean;
}

/** The Phone Use setup checklist: runtime, a connected phone or simulator, and Phone Use access. */
export function derivePhoneUseSetupChecklist(input: PhoneUseSetupInput, t: SetupChecklistTranslate): SetupChecklist {
  const state = input.deviceState;
  const runtime: SetupRow = (() => {
    const base = { id: "runtime", title: t("settings.devices.phoneSetup.runtime.title"), optional: false };
    switch (state?.hostStatus) {
      case undefined:
        return { ...base, status: "waiting", detail: t("settings.devices.phoneSetup.runtime.starting"), action: null };
      case "ready":
      case "idle":
        return { ...base, status: "ready", detail: t("settings.devices.phoneSetup.runtime.ready"), action: null };
      case "disabled":
        return {
          ...base,
          status: "pending",
          detail: t("settings.devices.phoneSetup.runtime.off"),
          action: "turn_on_device_support",
        };
      case "failed":
        return { ...base, status: "blocked", detail: t("settings.devices.phoneSetup.runtime.failed"), action: "check_again" };
      default:
        return { ...base, status: "waiting", detail: t("settings.devices.phoneSetup.runtime.starting"), action: null };
    }
  })();
  const usable = (state?.devices ?? []).filter((device) => device.physical || device.booted);
  const first = usable[0];
  const device: SetupRow = first
    ? {
        id: "device",
        status: "ready",
        title: t("settings.devices.phoneSetup.device.title"),
        detail: t("settings.devices.phoneSetup.device.ready", { name: first.name, count: usable.length }),
        action: null,
        optional: false,
      }
    : {
        id: "device",
        status: state === null ? "waiting" : "pending",
        title: t("settings.devices.phoneSetup.device.title"),
        detail: t("settings.devices.phoneSetup.device.none"),
        action: "check_again",
        optional: false,
      };
  const accessOn = state?.agentAccessEnabled === true && !input.phoneSkillDisabled;
  const access: SetupRow = {
    id: "access",
    status: accessOn ? "ready" : state === null ? "waiting" : "pending",
    title: t("settings.devices.phoneSetup.access.title"),
    detail: accessOn
      ? t("settings.devices.phoneSetup.access.ready")
      : input.phoneSkillDisabled
        ? t("settings.devices.phoneSetup.access.skillOff")
        : t("settings.devices.phoneSetup.access.off"),
    action: accessOn || state === null ? null : "allow_phone_use",
    optional: false,
  };
  return checklist([runtime, device, access]);
}

