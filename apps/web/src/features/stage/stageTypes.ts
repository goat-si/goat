// Stage Mode (Part 15 P15-4) types. The feature is an L3 unit (scripts/frontend-layers.json): the shell adapter
// (preview-sessions/StageModeHost.tsx) maps preview cards, device state, thread lines and copy onto these shapes.
import type { ReactNode } from "react";

export type StageSurfaceKind = "desktop" | "browser" | "device";
export type StageSurfaceStatus = "working" | "waiting" | "paused" | "stopped";

/** bootedByYou: a simulator or emulator the person booted. yourDevice: a physical phone (GOAT never powers one off). */
export type StageDeviceOwnership = "bootedByYou" | "yourDevice";

export interface StageDeviceInfo {
  readonly platform: "ios" | "android";
  readonly physical: boolean;
}

/** One live surface the agent drives: an app window, a browser tab, or a phone or simulator. */
export interface StageSurface {
  readonly id: string;
  readonly kind: StageSurfaceKind;
  readonly title: string;
  readonly status: StageSurfaceStatus;
  /** The agent is held off this surface now, as the host reports it (a granted live-view lease, a paused device). */
  readonly yielded: boolean;
  /**
   * How the person's press yields it. hold: the stage takes the surface (live-view lease, or a simulator's pause) and
   * the person hands it back with Resume. codrive: the press goes straight to the surface and the host yields the agent
   * on the person's input itself (a physical phone: pausing one would also refuse the person's own touches).
   */
  readonly yieldMode: "hold" | "codrive";
  readonly device?: StageDeviceInfo | undefined;
  /** Where the surface runs when that is not this machine: another machine, or another device host. */
  readonly place?: string | undefined;
  /** Who owns the running device, when GOAT will never shut it down: the person booted the simulator, or it is their phone. */
  readonly ownership?: StageDeviceOwnership | undefined;
}

export type StagePlanStatus = "pending" | "running" | "completed";

export interface StagePlanStep {
  readonly id: string;
  readonly text: string;
  readonly status: StagePlanStatus;
}

/** One answered (or running) screen operation, from the host-sanitised ScreenRunMeta receipts: never typed text. */
export interface StageActionRow {
  readonly key: string;
  /** The operation's method (fixed host vocabulary: click, type_text, press_key, phone_tap, ...). */
  readonly method: string;
  readonly verb: string;
  readonly subject: string | null;
  /** A named key or Cmd/Ctrl chord, only for press_key (goat2-contracts safe_screen_shortcut). */
  readonly shortcut: string | null;
  /** The surface the cell was bound to (its last host-written target label), so a surface's HUD shows only its own keys. */
  readonly target: { readonly kind: string; readonly label: string; readonly tabId: string | null } | null;
  readonly state: "running" | "done" | "failed";
}

/** What the last screen operation pressed, for the HUD's keystroke chip. */
export type StageKeystroke = { readonly kind: "shortcut"; readonly text: string } | { readonly kind: "typing" };

/** The agent's action as the HUD draws it over the stage picture. */
export interface StageHudState {
  /** The cursor's place as a fraction of the target's width and height; null when the host sent none. */
  readonly point: { readonly fx: number; readonly fy: number } | null;
  /** The cursor phase (moving, acting, thinking, resting); null when no cursor is known. */
  readonly phase: string | null;
  readonly needsYou: boolean;
  readonly keystroke: StageKeystroke | null;
}

export interface StageCopy {
  /** The stage pane's accessible name. */
  readonly region: string;
  readonly railLabel: string;
  readonly surfaces: string;
  readonly exit: string;
  readonly appLock: string;
  readonly appLockOnHint: string;
  readonly appLockOffHint: string;
  readonly resume: string;
  readonly stop: string;
  readonly stopHint: string;
  readonly inControl: string;
  /** While the host has not answered the yield yet. */
  readonly yielding: string;
  readonly bootedByYou: string;
  readonly yourDevice: string;
  readonly physical: string;
  readonly simulator: string;
  readonly empty: string;
  readonly plan: string;
  /** The spoken state of a plan step: its mark is only drawn. */
  readonly planStatus: Readonly<Record<StagePlanStatus, string>>;
  readonly actions: string;
  readonly noActions: string;
  readonly typing: string;
  readonly tileLeft?: string;
  readonly tileRight?: string;
  readonly tileRestore?: string;
  readonly status: Readonly<Record<StageSurfaceStatus, string>>;
  /** The localized verb for an action row ("Clicked", "Typing", ...). */
  readonly action: (row: StageActionRow) => string;
}

/** The shell's icons (the app's one 1.75px SVG set), passed in because a feature does not import shell modules. */
export interface StageIcons {
  readonly stage: ReactNode;
  readonly exit: ReactNode;
  readonly stop: ReactNode;
  readonly resume: ReactNode;
  readonly lock: ReactNode;
  readonly desktop: ReactNode;
  readonly browser: ReactNode;
  readonly device: ReactNode;
}
