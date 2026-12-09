// Browser localStorage persistence and cross-tab reactive stores for Web Setup Checklist
// and crash/reload onboarding checkpoint recovery.
import { useSyncExternalStore } from "react";
import {
  parseOnboardingChecklistPrefs,
  parseOnboardingCheckpoint,
  reconcileOnboardingCheckpoint,
  recordCheckpointLaunchAttempt,
  serializeOnboardingChecklistPrefs,
  serializeOnboardingCheckpoint,
  type OnboardingChecklistPrefs,
  type OnboardingCheckpoint,
  type OnboardingLiveTruth,
  type OnboardingRecoveryDecision,
} from "@goat2/client";

const CHECKLIST_PREFS_KEY = "goat2.setupChecklist.v1";
const CHECKPOINT_KEY = "goat2.onboarding.checkpoint.v1";
const LAUNCH_SESSION_ID = `web-${Math.random().toString(36).slice(2, 10)}`;

const listeners = new Set<() => void>();
let storageBound = false;
let launchTracked = false;
let cachedPrefsRaw: string | null | undefined;
let cachedPrefs: OnboardingChecklistPrefs = { dismissed: false, dismissedAtMs: null };
let cachedCheckpointRaw: string | null | undefined;
let cachedCheckpoint: OnboardingCheckpoint | null = null;

function notify(): void {
  cachedPrefsRaw = undefined;
  cachedCheckpointRaw = undefined;
  for (const listener of [...listeners]) listener();
}

function bindStorageListener(): void {
  if (storageBound || typeof window === "undefined") return;
  storageBound = true;
  window.addEventListener("storage", (event) => {
    if (event.key === null || event.key === CHECKLIST_PREFS_KEY || event.key === CHECKPOINT_KEY) {
      notify();
    }
  });
}

function safeGet(key: string): string | null {
  try {
    return typeof window !== "undefined" ? window.localStorage.getItem(key) : null;
  } catch {
    return null;
  }
}

function safeSet(key: string, value: string): void {
  try {
    if (typeof window !== "undefined") window.localStorage.setItem(key, value);
  } catch {
    // Private browsing or quota full: keep in-memory UX functional without throwing.
  }
}

function safeRemove(key: string): void {
  try {
    if (typeof window !== "undefined") window.localStorage.removeItem(key);
  } catch {
    // Ignore restricted storage environments.
  }
}

function trackLaunchAttemptOnce(): void {
  if (launchTracked) return;
  launchTracked = true;
  const parsed = parseOnboardingCheckpoint(safeGet(CHECKPOINT_KEY));
  if (!parsed) return;
  const tracked = recordCheckpointLaunchAttempt(parsed, LAUNCH_SESSION_ID, Date.now());
  if (tracked !== parsed) {
    safeSet(CHECKPOINT_KEY, serializeOnboardingCheckpoint(tracked));
    cachedCheckpointRaw = undefined;
  }
}

function subscribe(listener: () => void): () => void {
  bindStorageListener();
  trackLaunchAttemptOnce();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getChecklistPrefsSnapshot(): OnboardingChecklistPrefs {
  const raw = safeGet(CHECKLIST_PREFS_KEY);
  if (raw === cachedPrefsRaw) return cachedPrefs;
  cachedPrefsRaw = raw;
  cachedPrefs = parseOnboardingChecklistPrefs(raw);
  return cachedPrefs;
}

function getCheckpointSnapshot(): OnboardingCheckpoint | null {
  const raw = safeGet(CHECKPOINT_KEY);
  if (raw === cachedCheckpointRaw) return cachedCheckpoint;
  cachedCheckpointRaw = raw;
  cachedCheckpoint = parseOnboardingCheckpoint(raw);
  return cachedCheckpoint;
}

export function useOnboardingChecklistPrefs(): OnboardingChecklistPrefs {
  return useSyncExternalStore(subscribe, getChecklistPrefsSnapshot, getChecklistPrefsSnapshot);
}

export function setOnboardingChecklistDismissed(dismissed: boolean): void {
  const next: OnboardingChecklistPrefs = {
    dismissed,
    dismissedAtMs: dismissed ? Date.now() : null,
  };
  safeSet(CHECKLIST_PREFS_KEY, serializeOnboardingChecklistPrefs(next));
  notify();
}

export function useOnboardingCheckpoint(): OnboardingCheckpoint | null {
  return useSyncExternalStore(subscribe, getCheckpointSnapshot, getCheckpointSnapshot);
}

export function clearWebOnboardingCheckpoint(): void {
  safeRemove(CHECKPOINT_KEY);
  notify();
}

export function evaluateWebOnboardingCheckpoint(
  checkpoint: OnboardingCheckpoint | null,
  truth: OnboardingLiveTruth,
  nowMs = Date.now(),
): OnboardingRecoveryDecision {
  return reconcileOnboardingCheckpoint(checkpoint, truth, nowMs);
}
