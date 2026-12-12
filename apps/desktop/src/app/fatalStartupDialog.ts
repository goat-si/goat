// A startup failure the person has to see before GOAT quits (#5639, #5631): a short title, the cause and what to do,
// with the technical detail kept second and a Copy Details button, then a nonzero exit in every case. A dialog that
// throws still ends the process, with the detail on stderr.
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
  writeClipboard(text: string): void;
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
    if (choice === 1) deps.writeClipboard(error.message + "\n\n" + error.detail);
  } catch (failure) {
    deps.writeStderr(error.message + ": " + error.detail.replaceAll("\n", " ") + " (the dialog failed: " + String(failure) + ")");
  } finally {
    deps.exit(error.exitCode);
  }
}
