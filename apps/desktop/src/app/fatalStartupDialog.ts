// A startup failure the person has to see before GOAT quits (#5639, #5631): a short title, the cause and what to do,
// with the technical detail kept second and a Copy Details button, then a nonzero exit in every case. A dialog that
// throws still ends the process, with the detail on stderr.

/** How long a Copy Details write may take before the run exits anyway. */
export const FATAL_COPY_WAIT_MS = 2_000;

export interface FatalStartupDialogDeps {
  showMessageBoxSync(options: {
    readonly type: "error";
    readonly title: string;
    readonly message: string;
    readonly detail: string;
    readonly buttons: string[];
    readonly defaultId: number;
    readonly cancelId: number;
    readonly noLink: boolean;
  }): number;
  /** Electron 45's clipboard.writeText answers a promise: the run exits once it settled. */
  writeClipboard(text: string): void | Promise<void>;
  writeStderr(line: string): void;
  exit(code: number): void;
}

export interface FatalStartupError {
  readonly title: string;
  readonly message: string;
  readonly detail: string;
  readonly quitLabel: string;
  readonly copyLabel: string;
  readonly exitCode: number;
}

export function showFatalStartupError(deps: FatalStartupDialogDeps, error: FatalStartupError): void {
  let copying: Promise<void> | null = null;
  try {
    const choice = deps.showMessageBoxSync({
      type: "error",
      title: error.title,
      message: error.message,
      detail: error.detail,
      buttons: [error.quitLabel, error.copyLabel],
      defaultId: 0,
      cancelId: 0,
      noLink: true,
    });
    if (choice === 1) copying = Promise.resolve(deps.writeClipboard(error.message + "\n\n" + error.detail));
  } catch (failure) {
    deps.writeStderr(error.message + ": " + error.detail.replaceAll("\n", " ") + " (the dialog failed: " + String(failure) + ")");
  }
  if (copying === null) {
    deps.exit(error.exitCode);
    return;
  }
  // Exiting before the write settles can drop the copy; a write that never settles still ends the run.
  let exited = false;
  const exit = () => {
    if (exited) return;
    exited = true;
    clearTimeout(timer);
    deps.exit(error.exitCode);
  };
  const timer = setTimeout(exit, FATAL_COPY_WAIT_MS);
  copying.then(exit, (failure: unknown) => {
    deps.writeStderr(error.message + ": " + error.detail.replaceAll("\n", " ") + " (Copy Details failed: " + String(failure) + ")");
    exit();
  });
}
