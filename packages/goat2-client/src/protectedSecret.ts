/**
 * Shared 4-layer protected secret state machine for Web and Mobile secret/handoff UIs.
 *
 * Enforces:
 * 1. 500ms clickjacking-defense arming delay after mount, visibility return, or refocus before
 *    reveal/copy actions become actionable.
 * 2. 60-second automatic re-masking timer for any revealed secret.
 * 3. Instant re-masking (with optional re-arm) on window blur, backgrounding, or submission.
 * 4. Accessibility label hygiene so secret values never leak into assistive labels or titles.
 */

export const PROTECTED_SECRET_ARM_DELAY_MS = 500;
export const PROTECTED_SECRET_AUTO_HIDE_MS = 60_000;

export type ProtectedSecretPhase = "arming" | "masked" | "revealed";

export interface ProtectedSecretOptions {
  readonly armDelayMs?: number | undefined;
  readonly autoHideMs?: number | undefined;
}

export interface ProtectedSecretState {
  readonly phase: ProtectedSecretPhase;
  readonly revealed: boolean;
  readonly armedAtMs: number;
  readonly autoHideAtMs: number | null;
  readonly armDelayMs: number;
  readonly autoHideMs: number;
}

function normalizeDuration(value: number | undefined, fallback: number): number {
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) return fallback;
  return Math.floor(value);
}

export function createProtectedSecretState(
  nowMs: number,
  options?: ProtectedSecretOptions,
): ProtectedSecretState {
  const armDelayMs = normalizeDuration(options?.armDelayMs, PROTECTED_SECRET_ARM_DELAY_MS);
  const autoHideMs = normalizeDuration(options?.autoHideMs, PROTECTED_SECRET_AUTO_HIDE_MS);
  return {
    phase: armDelayMs > 0 ? "arming" : "masked",
    revealed: false,
    armedAtMs: nowMs + armDelayMs,
    autoHideAtMs: null,
    armDelayMs,
    autoHideMs,
  };
}

export function isProtectedActionArmed(state: ProtectedSecretState, nowMs: number): boolean {
  return nowMs >= state.armedAtMs;
}

export function remainingArmDelayMs(state: ProtectedSecretState, nowMs: number): number {
  return Math.max(0, state.armedAtMs - nowMs);
}

export function armProtectedSecret(
  state: ProtectedSecretState,
  nowMs: number,
): ProtectedSecretState {
  if (state.phase !== "arming" || !isProtectedActionArmed(state, nowMs)) return state;
  return {
    ...state,
    phase: "masked",
    revealed: false,
  };
}

export function requestProtectedReveal(
  state: ProtectedSecretState,
  nowMs: number,
): ProtectedSecretState {
  if (!isProtectedActionArmed(state, nowMs)) return state;
  return {
    ...state,
    phase: "revealed",
    revealed: true,
    autoHideAtMs: state.autoHideMs > 0 ? nowMs + state.autoHideMs : null,
  };
}

export function maskProtectedSecret(
  state: ProtectedSecretState,
  nowMs: number,
  options?: { readonly rearm?: boolean | undefined },
): ProtectedSecretState {
  const rearm = options?.rearm === true && state.armDelayMs > 0;
  return {
    ...state,
    phase: rearm ? "arming" : "masked",
    revealed: false,
    armedAtMs: rearm ? nowMs + state.armDelayMs : Math.min(state.armedAtMs, nowMs),
    autoHideAtMs: null,
  };
}

export function remainingAutoHideMs(state: ProtectedSecretState, nowMs: number): number {
  if (!state.revealed || state.autoHideAtMs === null) return 0;
  return Math.max(0, state.autoHideAtMs - nowMs);
}

export function isAutoHideExpired(state: ProtectedSecretState, nowMs: number): boolean {
  return state.revealed && state.autoHideAtMs !== null && nowMs >= state.autoHideAtMs;
}

/**
 * Ensures an accessibility label never echoes a raw secret value back into the DOM or assistive tree.
 */
export function sanitizeAccessibleSecretLabel(
  label: string | null | undefined,
  fallback: string,
  secretValue?: string | null,
): string {
  const trimmed = (label ?? "").trim();
  if (trimmed.length === 0) return fallback;
  const candidateSecret = (secretValue ?? "").trim();
  if (candidateSecret.length > 0 && trimmed.includes(candidateSecret)) {
    return fallback;
  }
  return trimmed;
}

/**
 * Sensitive text surfaces containing non-empty secret material should stay concealed from passive
 * assistive tree scraping regardless of visual reveal state.
 */
export function shouldConcealFromAssistiveTree(
  _revealed: boolean,
  hasSensitiveValue: boolean,
): boolean {
  return hasSensitiveValue;
}
