// Whether quitting asks first (PRD /lifecycle "앱을 끌 때"), as a pure decision so it is tested on
// its own. Only a confirmed zero lets a person's quit stop an owned host without asking: when the
// count cannot be read, the work may be running, so the question is asked anyway.

export type QuitPrompt =
  | { readonly kind: "none" }
  | { readonly kind: "count"; readonly busyThreads: number }
  | { readonly kind: "unknown" };

export function quitPrompt(input: {
  /** False for a quit from a signal (terminal closed): nobody can answer. */
  readonly ask: boolean;
  /** This app started the host and it is still running. */
  readonly ownedLive: boolean;
  /** GET /lifecycle answer, null when it could not be read. */
  readonly work: { readonly busyThreads: number } | null;
}): QuitPrompt {
  if (!input.ask || !input.ownedLive) return { kind: "none" };
  if (input.work === null) return { kind: "unknown" };
  if (input.work.busyThreads === 0) return { kind: "none" };
  return { kind: "count", busyThreads: input.work.busyThreads };
}

export const QUIT_BUTTONS = ["Keep Running in Background", "Quit and Stop", "Cancel"] as const;

export function quitDialogText(prompt: Exclude<QuitPrompt, { kind: "none" }>): { message: string; detail: string } {
  if (prompt.kind === "count") {
    const n = prompt.busyThreads;
    return {
      message: `${n} ${n === 1 ? "thread" : "threads"} running on this Mac will stop`,
      detail: "Keep GOAT 2 running in the background to let them finish, or quit and stop them.",
    };
  }
  return {
    message: "Work running on this Mac may stop",
    detail: "GOAT 2 could not check whether threads are running. Keep it running in the background, or quit and stop it.",
  };
}
