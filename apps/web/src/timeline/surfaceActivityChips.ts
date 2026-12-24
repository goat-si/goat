// Pure derivation of live/completed 3-Use activity chips (Browser, Computer, Phone)
// strictly from host-sanitized ScreenRunMeta facts (never raw arguments, secrets, or paths).
import type { ScreenRunMeta, ScreenTargetLabel } from "@goat2/contracts-rs";
import type { SurfaceUseKind } from "../components/icons/SurfaceUseIcons.tsx";
import type { WebTranslationKey } from "../i18n/index.ts";

export type SurfaceActivityActionKey =
  | "navigating"
  | "reading"
  | "clicking"
  | "typing"
  | "filling"
  | "scrolling"
  | "reloading"
  | "observing"
  | "openingApp"
  | "focusing"
  | "pressingKey"
  | "tapping"
  | "swiping"
  | "waiting"
  | "claimingControl";

export interface SurfaceActivityChipItem {
  readonly surface: SurfaceUseKind;
  readonly targetKind: "tab" | "app" | "phone";
  readonly targetLabel: string;
  readonly bundleId?: string | undefined;
  readonly iconHash?: string | undefined;
  readonly actionKey: SurfaceActivityActionKey | null;
  readonly running: boolean;
}

export interface PrimarySurfaceIconTarget {
  readonly surface: SurfaceUseKind;
  readonly iconHash?: string | undefined;
  readonly bundleId?: string | undefined;
  readonly appName?: string | undefined;
}

export interface SurfaceActivityModel {
  readonly chips: ReadonlyArray<SurfaceActivityChipItem>;
  readonly overflowTargetCount: number;
  readonly primaryActionKey: SurfaceActivityActionKey | null;
  readonly primarySurface: SurfaceUseKind;
  readonly running: boolean;
}

const MAX_VISIBLE_TARGET_CHIPS = 2;

const LIVE_VERB_KEYS: Readonly<Record<SurfaceActivityActionKey, WebTranslationKey>> = {
  navigating: "screenCell.live.navigating",
  reading: "screenCell.live.reading",
  clicking: "screenCell.live.clicking",
  typing: "screenCell.live.typing",
  filling: "screenCell.live.filling",
  scrolling: "screenCell.live.scrolling",
  reloading: "screenCell.live.reloading",
  observing: "screenCell.live.observing",
  openingApp: "screenCell.live.openingApp",
  focusing: "screenCell.live.focusing",
  pressingKey: "screenCell.live.pressingKey",
  tapping: "screenCell.live.tapping",
  swiping: "screenCell.live.swiping",
  waiting: "screenCell.live.waiting",
  claimingControl: "screenCell.live.claimingControl",
};

const DONE_VERB_KEYS: Readonly<Record<SurfaceActivityActionKey, WebTranslationKey>> = {
  navigating: "screenCell.done.navigating",
  reading: "screenCell.done.reading",
  clicking: "screenCell.done.clicking",
  typing: "screenCell.done.typing",
  filling: "screenCell.done.filling",
  scrolling: "screenCell.done.scrolling",
  reloading: "screenCell.done.reloading",
  observing: "screenCell.done.observing",
  openingApp: "screenCell.done.openingApp",
  focusing: "screenCell.done.focusing",
  pressingKey: "screenCell.done.pressingKey",
  tapping: "screenCell.done.tapping",
  swiping: "screenCell.done.swiping",
  waiting: "screenCell.done.waiting",
  claimingControl: "screenCell.done.claimingControl",
};

export function surfaceActivityVerbKey(
  action: SurfaceActivityActionKey,
  running: boolean,
): WebTranslationKey {
  return running ? LIVE_VERB_KEYS[action] : DONE_VERB_KEYS[action];
}

function surfaceForTargetKind(kind: string): SurfaceUseKind {
  if (kind === "phone") return "phone";
  if (kind === "app") return "computer";
  return "browser";
}

function targetKindForSurface(surface: SurfaceUseKind): "tab" | "app" | "phone" {
  if (surface === "phone") return "phone";
  if (surface === "computer") return "app";
  return "tab";
}

function inferSurfaceFromToken(raw: string): SurfaceUseKind | null {
  const token = raw.trim().toLowerCase();
  if (token.startsWith("phone")) return "phone";
  if (
    token.startsWith("tab_") ||
    token.includes("_tab") ||
    token === "opentab" ||
    token === "navigatetab" ||
    token === "readpage" ||
    token === "read_page" ||
    token === "reloadtab" ||
    token === "closetab" ||
    token === "listtabs" ||
    token === "tabstatus" ||
    token === "fetchtab"
  ) {
    return "browser";
  }
  if (
    token === "launch_app" ||
    token === "launchapp" ||
    token === "bind_app" ||
    token === "bindapp" ||
    token === "bring_to_front" ||
    token === "bringtofront" ||
    token === "list_apps" ||
    token === "list_windows" ||
    token === "get_window_state" ||
    token === "get_accessibility_tree" ||
    token === "invoke_menu" ||
    token === "invokemenu"
  ) {
    return "computer";
  }
  return null;
}

/** The activity a screen operation's method or verb names (fixed host vocabulary), or null when it names none. */
export function surfaceActivityActionForToken(
  raw: string,
  surface: SurfaceUseKind,
): SurfaceActivityActionKey | null {
  const token = raw.trim().toLowerCase();
  switch (token) {
    case "open_tab":
    case "navigate_tab":
    case "opentab":
    case "navigatetab":
    case "navigate":
    case "open":
    case "back_tab":
    case "forward_tab":
    case "back":
    case "forward":
      return "navigating";
    case "read_page":
    case "readpage":
    case "tab_status":
    case "tabstatus":
    case "tab_logs":
    case "tab_network":
    case "tab_analyze":
    case "fetch_tab":
    case "fetch":
      return "reading";
    case "reload_tab":
    case "reloadtab":
    case "reload":
      return "reloading";
    case "click":
    case "right_click":
    case "rightclick":
    case "right-click":
    case "hover":
    case "drag":
    case "select":
    case "invoke_menu":
    case "invokemenu":
    case "menu":
      return "clicking";
    case "type_text":
    case "typetext":
    case "type":
    case "set_value":
    case "setvalue":
    case "phonetype":
    case "phone_type":
      return "typing";
    case "tab_fill_secret":
    case "tab_fill_login":
    case "tab_fill_card":
    case "tab_fill_one_time_code":
    case "fillsecret":
    case "fill secret":
    case "phone_fill_secret":
    case "phonefillsecret":
      return "filling";
    case "scroll":
      return "scrolling";
    case "launch_app":
    case "launchapp":
    case "launch":
    case "phone_open_app":
    case "phoneopenapp":
    case "open app":
      return "openingApp";
    case "bring_to_front":
    case "bringtofront":
    case "focus":
      return "focusing";
    case "press_key":
    case "presskey":
    case "press key":
    case "phone_press":
    case "phonepress":
    case "phone_press_key":
    case "phonepresskey":
    case "press":
      return "pressingKey";
    case "phone_tap":
    case "phonetap":
    case "tap":
      return "tapping";
    case "phone_swipe":
    case "phoneswipe":
    case "swipe":
      return "swiping";
    case "wait_for":
    case "waitfor":
    case "phone_wait_for":
    case "phonewaitfor":
    case "phone_wait_gone":
    case "phonewaitgone":
    case "phone_wait_stable":
    case "phonewaitstable":
    case "phone_wait_auth":
    case "phonewaitauth":
      return "waiting";
    case "phone_claim_control":
    case "phoneclaimcontrol":
    case "claim control":
      return "claimingControl";
    case "observe":
    case "screenshot":
    case "find_text":
    case "verify_state":
    case "get_window_state":
    case "get_accessibility_tree":
    case "list_apps":
    case "list_windows":
    case "list_tabs":
    case "phone_observe":
    case "phoneobserve":
    case "phone_describe":
    case "phonedescribe":
    case "phone_bind":
    case "phonebind":
      return surface === "browser" ? "reading" : "observing";
    case "input":
      return surface === "phone" ? "tapping" : "clicking";
    default:
      return null;
  }
}

function collectSafeTargets(screenRun: ScreenRunMeta): ReadonlyArray<ScreenTargetLabel> {
  if (screenRun.targets && screenRun.targets.length > 0) {
    return screenRun.targets;
  }
  const seen = new Set<string>();
  const fromCalls: ScreenTargetLabel[] = [];
  for (const call of screenRun.calls ?? []) {
    const subject = call.subject;
    if (!subject) continue;
    const key = `${subject.kind}:${subject.label}`;
    if (seen.has(key)) continue;
    seen.add(key);
    fromCalls.push(subject);
  }
  return fromCalls;
}

function resolvePrimaryAction(
  screenRun: ScreenRunMeta,
  surface: SurfaceUseKind,
): SurfaceActivityActionKey | null {
  const calls = screenRun.calls ?? [];
  for (let i = calls.length - 1; i >= 0; i -= 1) {
    const call = calls[i];
    if (!call) continue;
    const mapped =
      surfaceActivityActionForToken(call.method, surface) ?? surfaceActivityActionForToken(call.verb, surface);
    if (mapped !== null) return mapped;
  }
  const steps = screenRun.steps ?? [];
  for (let i = steps.length - 1; i >= 0; i -= 1) {
    const step = steps[i];
    if (!step) continue;
    const mapped = surfaceActivityActionForToken(step, surface);
    if (mapped !== null) return mapped;
  }
  if (screenRun.action) {
    return surfaceActivityActionForToken(screenRun.action, surface);
  }
  return null;
}

function inferPrimarySurface(
  targets: ReadonlyArray<ScreenTargetLabel>,
  screenRun: ScreenRunMeta,
): SurfaceUseKind {
  const lastTarget = targets.at(-1);
  if (lastTarget) return surfaceForTargetKind(lastTarget.kind);
  const calls = screenRun.calls ?? [];
  for (let i = calls.length - 1; i >= 0; i -= 1) {
    const call = calls[i];
    if (!call) continue;
    const inferred = inferSurfaceFromToken(call.method);
    if (inferred !== null) return inferred;
  }
  const steps = screenRun.steps ?? [];
  for (let i = steps.length - 1; i >= 0; i -= 1) {
    const step = steps[i];
    if (!step) continue;
    const inferred = inferSurfaceFromToken(step);
    if (inferred !== null) return inferred;
  }
  return screenRun.action === "launch" ? "computer" : "browser";
}

export function inferScreenRunSurface(screenRun: ScreenRunMeta): SurfaceUseKind {
  return inferPrimarySurface(collectSafeTargets(screenRun), screenRun);
}

export function primarySurfaceIconTarget(screenRun: ScreenRunMeta): PrimarySurfaceIconTarget {
  const targets = collectSafeTargets(screenRun);
  const surface = inferPrimarySurface(targets, screenRun);
  const lastTarget = targets.at(-1);
  if (!lastTarget) {
    return { surface };
  }
  return {
    surface,
    ...(lastTarget.iconHash ? { iconHash: lastTarget.iconHash } : {}),
    ...(lastTarget.kind === "app"
      ? {
          ...(lastTarget.bundleId ? { bundleId: lastTarget.bundleId } : {}),
          appName: lastTarget.label,
        }
      : {}),
  };
}

export function deriveSurfaceActivity(
  screenRun: ScreenRunMeta,
): SurfaceActivityModel | null {
  const targets = collectSafeTargets(screenRun);
  const running = screenRun.status === "running";
  const primarySurface = inferPrimarySurface(targets, screenRun);
  const primaryActionKey = resolvePrimaryAction(screenRun, primarySurface);

  if (targets.length === 0 && primaryActionKey === null) {
    return null;
  }

  const visibleTargets = targets.slice(0, MAX_VISIBLE_TARGET_CHIPS);
  const overflowTargetCount = Math.max(0, targets.length - visibleTargets.length);

  const chips: SurfaceActivityChipItem[] = visibleTargets.map((target, index) => {
    const surface = surfaceForTargetKind(target.kind);
    const isPrimary = index === visibleTargets.length - 1;
    return {
      surface,
      targetKind: targetKindForSurface(surface),
      targetLabel: target.label,
      ...(target.kind === "app" || target.kind === "phone"
        ? target.bundleId
          ? { bundleId: target.bundleId }
          : {}
        : {}),
      ...(target.iconHash ? { iconHash: target.iconHash } : {}),
      actionKey: isPrimary ? resolvePrimaryAction(screenRun, surface) : null,
      running: running && isPrimary,
    };
  });

  return {
    chips,
    overflowTargetCount,
    primaryActionKey,
    primarySurface,
    running,
  };
}
