// Whether this Linux run has Chromium's sandbox, and what GOAT remembers about it between runs (linuxSandboxProbe.ts holds
// the rules). One small file keeps two facts: the version that last found chrome-sandbox set up, so a helper lost in an
// in-place update is noticed, and the person's answer about external pages without a sandbox.
import { lstat, readFile, realpath, stat } from "node:fs/promises";
import { writeFileAtomic } from "../updates/writeFileAtomic.ts";
import {
  chromiumSandboxLogLine,
  chromiumSandboxStatus,
  isNosuidMount,
  type ChromeSandboxHelper,
  type ChromiumSandboxStatus,
} from "./linuxSandboxProbe.ts";

interface SandboxRecord {
  readonly helperReadyIn: string | null;
  readonly externalPagesAllowed: boolean;
}

export interface ChromiumSandboxMonitor {
  /** Fixed for the run: Chromium takes its sandbox switch at start only. */
  readonly sandboxed: boolean;
  /** Reads and refreshes the record and logs this run's state once. */
  start(): Promise<void>;
  /** Looks at the helper again, so a fix made while the app runs shows. */
  status(): Promise<ChromiumSandboxStatus>;
  externalPagesAllowed(): Promise<boolean>;
  allowExternalPages(): Promise<void>;
}

export interface ChromiumSandboxMonitorOptions {
  readonly noSandboxSwitch: boolean;
  readonly helperPath: string;
  readonly stateFile: string;
  readonly appVersion: string;
  readonly log: (line: string) => void;
  readonly readHelper?: (helperPath: string) => Promise<ChromeSandboxHelper>;
}

interface HelperStat {
  readonly uid: number;
  readonly mode: number;
  readonly nlink: number;
  isFile(): boolean;
}

export interface HelperFs {
  readonly stat: (path: string) => Promise<HelperStat>;
  readonly lstat: (path: string) => Promise<HelperStat>;
  readonly realpath: (path: string) => Promise<string>;
  readonly mountinfo: () => Promise<string>;
}

const NODE_HELPER_FS: HelperFs = { stat, lstat, realpath, mountinfo: () => readFile("/proc/self/mountinfo", "utf8") };

/**
 * The launcher's test: `stat -Lc %u:%a` = 0:4755, following a symlink as Chromium does, and no nosuid mount. Only a plain
 * file with one name counts as "not_set_up": the command it leads to runs as root and must not reach another file.
 */
export async function readChromeSandboxHelper(helperPath: string, fs: HelperFs = NODE_HELPER_FS): Promise<ChromeSandboxHelper> {
  try {
    const info = await fs.stat(helperPath);
    const ready = info.isFile() && info.uid === 0 && (info.mode & 0o7777) === 0o4755;
    const own = await fs.lstat(helperPath);
    if (!ready && (!own.isFile() || own.nlink !== 1 || /[\u0000-\u001F\u007F]/u.test(helperPath))) return "missing";
    if (isNosuidMount(await fs.mountinfo(), await fs.realpath(helperPath))) return "blocked";
    return ready ? "ready" : "not_set_up";
  } catch {
    return "missing";
  }
}

function parseRecord(text: string): SandboxRecord {
  const raw: unknown = JSON.parse(text);
  const record = typeof raw === "object" && raw !== null ? (raw as Record<string, unknown>) : {};
  return {
    helperReadyIn: typeof record.helperReadyIn === "string" ? record.helperReadyIn : null,
    externalPagesAllowed: record.externalPagesAllowed === true,
  };
}

export function createChromiumSandboxMonitor(options: ChromiumSandboxMonitorOptions): ChromiumSandboxMonitor {
  const { helperPath, stateFile, appVersion, log } = options;
  const readHelper = options.readHelper ?? ((path: string) => readChromeSandboxHelper(path));
  const sandboxed = !options.noSandboxSwitch;
  let record: SandboxRecord = { helperReadyIn: null, externalPagesAllowed: false };
  let started: Promise<void> | undefined;
  let saving: Promise<void> = Promise.resolve();

  const update = (change: Partial<SandboxRecord>): Promise<void> => {
    const next = { ...record, ...change };
    if (next.helperReadyIn === record.helperReadyIn && next.externalPagesAllowed === record.externalPagesAllowed) return saving;
    record = next;
    saving = saving
      .then(() => writeFileAtomic(stateFile, JSON.stringify(next), { mode: 0o600 }))
      .catch((error: unknown) => log(`linux sandbox: could not save ${stateFile}: ${String(error)}`));
    return saving;
  };

  const observe = async (): Promise<ChromiumSandboxStatus> => {
    const helper = await readHelper(helperPath);
    const status = chromiumSandboxStatus({
      noSandboxSwitch: options.noSandboxSwitch, helperPath, helper, helperReadyIn: record.helperReadyIn, appVersion,
    });
    await update(helper === "ready" ? { helperReadyIn: appVersion } : {});
    return status;
  };

  const start = (): Promise<void> =>
    (started ??= (async () => {
      try {
        record = parseRecord(await readFile(stateFile, "utf8"));
      } catch (error) {
        // No file is the usual first run. A damaged one only means the question is asked again.
        if ((error as NodeJS.ErrnoException).code !== "ENOENT") log(`linux sandbox: ignoring ${stateFile}: ${String(error)}`);
      }
      // A run with a sandbox ends the earlier answer: losing the sandbox later is a new situation.
      if (sandboxed) await update({ externalPagesAllowed: false });
      log(chromiumSandboxLogLine(await observe()));
    })());

  return {
    sandboxed,
    start,
    status: async () => {
      await start();
      return observe();
    },
    externalPagesAllowed: async () => {
      await start();
      return record.externalPagesAllowed;
    },
    allowExternalPages: async () => {
      await start();
      await update({ externalPagesAllowed: true });
    },
  };
}

/** Settings > Security & System. Null for a frame that is not the app's own page and where there is nothing to report. */
export async function handleChromiumSandboxStatus<E>(
  event: E,
  trustedInvoke: (event: E) => boolean,
  current: Pick<ChromiumSandboxMonitor, "status"> | null,
): Promise<ChromiumSandboxStatus | null> {
  return current !== null && trustedInvoke(event) ? current.status() : null;
}
