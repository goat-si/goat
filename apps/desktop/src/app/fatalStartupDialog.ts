// A startup failure the person has to see before GOAT quits (#5639, #5631): a short title, the cause and what to do,
// with the technical detail kept second (raw V8 stack dumps stripped from the visible dialog while kept in Copy
// Details, legacy T3 brand leftovers and control characters scrubbed) and a Copy Details button, then a nonzero exit
// in every case. A dialog that throws still ends the process, with the detail on stderr.

/** How long a Copy Details write may take before the run exits anyway. */
export const FATAL_COPY_WAIT_MS = 2_000;
const MAX_VISIBLE_DETAIL_CHARS = 800;
const NON_NEWLINE_CONTROL_AND_BIDI = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f\u202a-\u202e\u2066-\u2069]/gu;
const LEGACY_T3_BRAND = /\b(?:T3\s+Code|T3Code|t3code)\b/giu;
const STACK_FRAME_LINE = /^\s+at\s+/u;

function scrubText(raw: string): string {
  return raw
    .replaceAll("\r\n", "\n")
    .replaceAll("\r", "\n")
    .replace(NON_NEWLINE_CONTROL_AND_BIDI, "")
    .replace(LEGACY_T3_BRAND, "GOAT");
}

function clampVisibleDetail(text: string): string {
  if (text.length <= MAX_VISIBLE_DETAIL_CHARS) return text;
  const kept: string[] = [];
  let units = 0;
  for (const ch of text) {
    if (units + ch.length > MAX_VISIBLE_DETAIL_CHARS - 1) break;
    kept.push(ch);
    units += ch.length;
  }
  return kept.join("").trimEnd() + "…";
}

function formatVisibleDetail(raw: string): string {
  const scrubbed = scrubText(raw);
  const lines = scrubbed.split("\n");
  const filtered = lines.filter((line) => !STACK_FRAME_LINE.test(line));
  const compact = filtered.join("\n").replace(/\n{3,}/gu, "\n\n").trim();
  const visible = compact.length > 0 ? compact : scrubbed.trim();
  return clampVisibleDetail(visible);
}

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
  const title = scrubText(error.title);
  const message = scrubText(error.message);
  const copyDetail = scrubText(error.detail);
  const visibleDetail = formatVisibleDetail(error.detail);
  let copying: Promise<void> | null = null;
  try {
    const choice = deps.showMessageBoxSync({
      type: "error",
      title,
      message,
      detail: visibleDetail,
      buttons: [scrubText(error.quitLabel), scrubText(error.copyLabel)],
      defaultId: 0,
      cancelId: 0,
      noLink: true,
    });
    if (choice === 1) copying = Promise.resolve(deps.writeClipboard(message + "\n\n" + copyDetail));
  } catch (failure) {
    deps.writeStderr(message + ": " + copyDetail.replaceAll("\n", " ") + " (the dialog failed: " + String(failure) + ")");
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
    deps.writeStderr(message + ": " + copyDetail.replaceAll("\n", " ") + " (Copy Details failed: " + String(failure) + ")");
    exit();
  });
}
