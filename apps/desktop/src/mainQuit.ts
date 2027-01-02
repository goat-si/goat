import { execFileSync } from "node:child_process";
import { realpathSync } from "node:fs";
import { join } from "node:path";
import type { App, BrowserWindow, Dialog } from "electron";
import type { DesktopPowerGuard } from "./app/DesktopPowerGuard.ts";
import { createQuitTrace, type QuitTrace, type QuitTraceTrigger } from "./app/quitTrace.ts";
import { desktopText } from "./i18n/desktopText.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import type { MacTccQuitClassification } from "./macTccQuitFilter.ts";
import { staysInPopups } from "./preview/leavePopups.ts";
import { quitButtons, quitDialogText, quitPrompt } from "./quitPrompt.ts";

const PREVIEW_CLOSE_ON_QUIT_MS = 2_000;
const CRASHPAD_PS_TIMEOUT_MS = 500;
const CRASHPAD_PS_MAX_BUFFER = 4 * 1024 * 1024;

function escapeRegExp(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

// Match the helper itself and its exact database path, which may contain spaces.
export function findMatchingCrashpadPids(
  psOutput: string,
  crashDirs: readonly string[],
  ownPid = process.pid,
): number[] {
  if (crashDirs.length === 0) return [];
  const patterns = crashDirs
    .filter((dir) => dir.length > 0)
    .map((dir) => new RegExp(`(?:^|\\s)--database=${escapeRegExp(dir)}(?=$|\\s--)`));
  if (patterns.length === 0) return [];
  const pids: number[] = [];
  for (const rawLine of psOutput.split("\n")) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    const spaceIdx = trimmed.search(/\s/);
    if (spaceIdx <= 0) continue;
    const pid = Number.parseInt(trimmed.slice(0, spaceIdx), 10);
    if (!Number.isFinite(pid) || pid <= 1 || pid === ownPid) continue;
    const cmd = trimmed.slice(spaceIdx).trimStart();
    const flagIdx = cmd.indexOf(" --");
    if (flagIdx <= 0) continue;
    const execPath = cmd.slice(0, flagIdx).trimEnd();
    if (execPath !== "chrome_crashpad_handler" && !execPath.endsWith("/chrome_crashpad_handler")) continue;
    const argsStr = cmd.slice(flagIdx + 1);
    if (patterns.some((re) => re.test(argsStr))) pids.push(pid);
  }
  return pids;
}

const CRASHPAD_VERSION_FLAG_RE = /(?:^|\s)--annotation=_version=(\S+)/;

// Missing version evidence cannot establish that a handler is stale.
export function findStaleCrashpadPids(
  psOutput: string,
  crashDirs: readonly string[],
  currentVersion: string,
  ownPid = process.pid,
): number[] {
  const expectedVersion = currentVersion.trim();
  if (crashDirs.length === 0 || expectedVersion.length === 0) return [];
  const patterns = crashDirs
    .filter((dir) => dir.length > 0)
    .map((dir) => new RegExp(`(?:^|\\s)--database=${escapeRegExp(dir)}(?=$|\\s--)`));
  if (patterns.length === 0) return [];
  const pids: number[] = [];
  for (const rawLine of psOutput.split("\n")) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    const spaceIdx = trimmed.search(/\s/);
    if (spaceIdx <= 0) continue;
    const pid = Number.parseInt(trimmed.slice(0, spaceIdx), 10);
    if (!Number.isFinite(pid) || pid <= 1 || pid === ownPid) continue;
    const cmd = trimmed.slice(spaceIdx).trimStart();
    const flagIdx = cmd.indexOf(" --");
    if (flagIdx <= 0) continue;
    const execPath = cmd.slice(0, flagIdx).trimEnd();
    if (execPath !== "chrome_crashpad_handler" && !execPath.endsWith("/chrome_crashpad_handler")) continue;
    const argsStr = cmd.slice(flagIdx + 1);
    if (!patterns.some((re) => re.test(argsStr))) continue;
    const versionMatch = CRASHPAD_VERSION_FLAG_RE.exec(argsStr);
    if (!versionMatch || !versionMatch[1]) continue;
    if (versionMatch[1] !== expectedVersion) pids.push(pid);
  }
  return pids;
}

function readPosixProcessTable(platform: NodeJS.Platform): string | null {
  const args = platform === "darwin" ? ["-axwwo", "pid=,command="] : ["-ww", "-eo", "pid=,args="];
  try {
    return execFileSync("/bin/ps", args, {
      encoding: "utf8",
      timeout: CRASHPAD_PS_TIMEOUT_MS,
      maxBuffer: CRASHPAD_PS_MAX_BUFFER,
      windowsHide: true,
    });
  } catch {
    return null;
  }
}

export function sweepStaleMacCrashpadHandlers(
  dataDir: string | undefined,
  currentVersion: string,
  log: (line: string) => void,
  platform: NodeJS.Platform = process.platform,
): number {
  if ((platform !== "darwin" && platform !== "linux") || !dataDir || currentVersion.trim().length === 0) return 0;
  const crashDir = join(dataDir, "crashes");
  const dirs = new Set<string>([crashDir]);
  try {
    const resolved = realpathSync(crashDir);
    if (resolved) dirs.add(resolved);
  } catch {
    // Directory may not exist yet; keep the literal path.
  }
  const psOutput = readPosixProcessTable(platform);
  if (psOutput === null) return 0;
  const pids = findStaleCrashpadPids(psOutput, [...dirs], currentVersion, process.pid);
  let stopped = 0;
  for (const pid of pids) {
    try {
      process.kill(pid, "SIGTERM");
      stopped += 1;
    } catch {
      // Process may have already exited (ESRCH) or be inaccessible (EPERM).
    }
  }
  if (stopped > 0) log(`startup: stopped ${stopped} stale crashpad handler(s)`);
  return stopped;
}

// Detached children inherit Mach exception ports on macOS (or crashpad handlers stay alive after
// crashes/updates on Linux), keeping old Crashpad handlers alive after an update or quit.
function stopMacCrashpadHandlers(
  dataDir: string | undefined,
  log: (line: string) => void,
  platform: NodeJS.Platform = process.platform,
): void {
  if (!dataDir) return;
  const crashDir = join(dataDir, "crashes");
  const dirs = new Set<string>([crashDir]);
  try {
    const resolved = realpathSync(crashDir);
    if (resolved) dirs.add(resolved);
  } catch {
    // Directory may not exist yet; keep the literal path.
  }
  const psOutput = readPosixProcessTable(platform);
  if (psOutput === null) return;
  const pids = findMatchingCrashpadPids(psOutput, [...dirs], process.pid);
  let stopped = 0;
  for (const pid of pids) {
    try {
      process.kill(pid, "SIGTERM");
      stopped += 1;
    } catch {
      // Process may have already exited (ESRCH) or be inaccessible (EPERM).
    }
  }
  if (stopped > 0) log(`quit: stopped ${stopped} crashpad handler(s)`);
}

export interface MainQuitApp {
  on(event: string, listener: (event: Electron.Event) => void): unknown;
  quit(): void;
  exit(exitCode?: number): void;
}

export interface MainQuitContext {
  readonly app: Pick<App, "on" | "quit" | "exit"> | MainQuitApp;
  readonly dialog: Pick<Dialog, "showMessageBox">;
  readonly platform?: NodeJS.Platform;
  readonly onSignal?: (signal: "SIGINT" | "SIGTERM" | "SIGHUP", listener: () => void) => void;
  readonly classifyMacTccQuit?: (event: Electron.Event) => MacTccQuitClassification;
  readonly log: (line: string) => void;
  readonly isInstalled: () => boolean;
  readonly abandonSubsystems: () => void;
  readonly supervisor: HostSupervisor;
  readonly dataDir?: string;
  /** The main window first. */
  readonly appWindows: () => readonly BrowserWindow[];
  readonly putWindowsAway: typeof import("./finishWindows.ts").putWindowsAway;
  /** Asks about the popups of websites with unsaved input. False: the person stays. */
  readonly leavesPopups: () => Promise<boolean>;
  readonly powerGuard: DesktopPowerGuard;
  readonly backgroundThrottling: { releaseAll(): void };
  readonly updater: () => {
    clearQuittingForUpdate(): void;
    cancelHandOff(): Promise<void>;
    isQuittingForUpdate(): boolean;
    preservedHost(): { readonly pid: number } | null;
    stopOwnedEngineGroups?(dataDir: string | undefined, ownedPid: number): Promise<void>;
    dispose(): void;
    installOnQuitVersion(): string | null;
    installOnQuit(): Promise<boolean>;
  };
  readonly passkey: () => { dispose(): Promise<void> | void };
  readonly cua: () => { dispose(): void };
  readonly shell: () => { stop(): Promise<void> | void };
  readonly screenRelay: () => { stop(): void };
  readonly permissionDock: () => { destroy(): void };
  readonly browserDownloads: () => { dispose(): void };
  readonly macSnapShot: () => { dispose(): void };
  readonly localPreview: () => { revokeAll(): void };
  readonly previewManager: () => { destroy(): Promise<void> };
  readonly desktopRuntime?: () => { dispose(): void } | undefined;
  // Reject new agent tabs during quit so they cannot spawn hidden windows.
  readonly onQuittingChange?: (quitting: boolean) => void;
  readonly cleanupCrashpad?: () => void;
}

function cleanupCrashpadOf(ctx: MainQuitContext, platform: NodeJS.Platform): void {
  try {
    if (ctx.cleanupCrashpad) ctx.cleanupCrashpad();
    else if (platform === "darwin" || platform === "linux") stopMacCrashpadHandlers(ctx.dataDir, ctx.log, platform);
  } catch {
    // Never let best-effort crashpad cleanup block app exit.
  }
}

function showBoxOf(ctx: MainQuitContext, opts: Electron.MessageBoxOptions) {
  // A question on a window that is out of sight would be out of sight too.
  const win = ctx.appWindows().find((one) => one.isVisible());
  // A popup that was asked about can be in front of it.
  win?.focus();
  return win ? ctx.dialog.showMessageBox(win, opts) : ctx.dialog.showMessageBox(opts);
}

type QuitAnswer = "stop" | "keep" | "cancel";
/**
 * GOAT closes the popups of websites last, when the host has stopped and Cancel would change nothing any more. Running work
 * is asked about after them, because it can start while somebody thinks about a popup.
 */
async function afterPopups(ctx: MainQuitContext, mayAsk: boolean, isCurrent: () => boolean, confirm: () => Promise<QuitAnswer>): Promise<QuitAnswer> {
  return (!mayAsk || await ctx.leavesPopups()) && isCurrent() ? confirm() : "cancel";
}

export function createMainQuit(ctx: MainQuitContext): {
  finishWillQuit(event: Electron.Event): void;
  registerBeforeQuit(): void;
  /** The windows had their time, and end with the app now. */
  hasWaited(): boolean;
  /** For a quit that was stopped after that. Otherwise every window would be put away for good. */
  bringBack(): void;
} {
  const platform = ctx.platform ?? process.platform;
  const onSig = ctx.onSignal ?? ((s: "SIGINT" | "SIGTERM" | "SIGHUP", fn: () => void) => { process.on(s, fn); });
  let previewClosed = false, previewClosing = false, hostStopped = false;
  let quitting = false, awaitingConfirm = false, gen = 0;
  let keepHost = false, skipInstall = false, fromSignal = false, fromTcc = false;
  let activeTrace: QuitTrace | null = null;
  let showWindows = () => {};
  const bringBack = () => {
    showWindows();
    showWindows = () => {};
    // An update that had its answers quits this way too.
    staysInPopups("quit");
    staysInPopups("update");
  };
  const inst = ctx.isInstalled, sup = ctx.supervisor;
  const cleanupCrashpad = () => cleanupCrashpadOf(ctx, platform);
  const ensureTrace = (trigger: QuitTraceTrigger): QuitTrace =>
    (activeTrace ??= createQuitTrace({ trigger, log: ctx.log }));
  const tccOf = (e: Electron.Event): MacTccQuitClassification =>
    ctx.classifyMacTccQuit?.(e) ?? { isTccQuit: false, source: "none" };
  const reset = () => {
    quitting = awaitingConfirm = fromSignal = fromTcc = skipInstall = false;
    activeTrace = null;
    ctx.onQuittingChange?.(false);
    bringBack();
  };
  /** GOAT stays. The windows of an update that was to go take input again. */
  const stays = async () => {
    reset();
    if (inst()) await ctx.updater().cancelHandOff();
  };

  async function confirmQuit(ask: boolean): Promise<"stop" | "keep" | "cancel"> {
    for (;;) {
      const { pid, mode } = sup.state;
      const ownedLive = mode === "owned" && pid !== null;
      const prompt = quitPrompt({ ask, ownedLive, work: ask && ownedLive ? await sup.workStatus() : null });
      const answer: "stop" | "keep" | "cancel" = prompt.kind === "none" ? "stop" : await showBoxOf(ctx, {
        type: "question", ...quitDialogText(prompt), buttons: quitButtons(), defaultId: 0, cancelId: 2,
      }).then(({ response }) => (response === 0 ? "keep" : response === 1 ? "stop" : "cancel"));
      if (sup.state.pid === pid && sup.state.mode === mode) return answer;
      if (answer === "cancel") return "cancel";
      ctx.log("quit: the host changed while asking; asking again");
    }
  }

  async function stopHostAndQuit(trace: QuitTrace): Promise<void> {
    const updating = !fromTcc && inst() && ctx.updater().isQuittingForUpdate();
    const retained = updating ? ctx.updater().preservedHost() : null;
    if (retained && (sup.state.mode !== "attached" || sup.state.pid !== retained.pid)) {
      await stays();
      ctx.log("quit: the retained host changed before the update; keeping the UI open");
      return;
    }
    // Swapping only the app would leave an idle attached host on the previous version.
    const installs = !updating && !skipInstall && inst() && sup.state.mode === "attached" && ctx.updater().installOnQuitVersion();
    if (installs) {
      const { kind } = await sup.stopForUpdate(installs, false).catch((error: unknown) => ({ kind: String(error) }));
      ctx.log("quit: attached host before the update to " + installs + ": " + (kind === "stopped" ? kind : "kept, " + kind));
    }
    keepHost = !updating && sup.state.mode === "attached";
    ctx.log(sup.state.mode === "attached" ? "quit: disconnecting from the host (it keeps running)" : "quit: stopping host group");
    if (inst()) ctx.cua().dispose();
    ctx.powerGuard.releaseAll();
    const pid = sup.state.mode === "owned" ? sup.state.pid : null;
    await Promise.allSettled([
      sup.stop(),
      ...(inst() ? [ctx.shell().stop(), ...(pid !== null && updating ? [ctx.updater().stopOwnedEngineGroups?.(ctx.dataDir, pid)] : [])] : []),
    ]);
    hostStopped = true;
    trace.mark("host-stop", "done");
    ctx.log("quit: host stopped or disconnected");
    ctx.app.quit();
  }

  function finishWillQuit(event: Electron.Event): void {
    ctx.onQuittingChange?.(true);
    const tcc = tccOf(event);
    if (tcc.isTccQuit) { fromTcc = true; skipInstall = true; }
    const trace = ensureTrace(fromTcc ? "restart" : "user");
    trace.mark("will-quit", `${ctx.isInstalled()}:${previewClosed}${fromTcc ? `:tcc(${tcc.cause ?? "active"})` : ""}`);
    if (!ctx.isInstalled()) {
      ctx.abandonSubsystems(); ctx.backgroundThrottling.releaseAll(); ctx.powerGuard.releaseAll();
      cleanupCrashpad();
      trace.mark("will-quit-done"); return;
    }
    const updater = ctx.updater();
    updater.clearQuittingForUpdate();
    ctx.backgroundThrottling.releaseAll(); ctx.cua().dispose(); ctx.powerGuard.releaseAll();
    ctx.permissionDock().destroy(); ctx.browserDownloads().dispose(); ctx.macSnapShot().dispose();
    ctx.localPreview().revokeAll(); ctx.desktopRuntime?.()?.dispose();
    if (previewClosed) { updater.dispose(); cleanupCrashpad(); return; }
    event.preventDefault();
    if (previewClosing) return;
    previewClosing = true;
    void (async () => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const timedOut = new Promise<"timeout">((r) => { timer = setTimeout(() => r("timeout"), PREVIEW_CLOSE_ON_QUIT_MS); });
      ctx.screenRelay().stop();
      const tasks: Array<Promise<unknown>> = [Promise.resolve(ctx.previewManager().destroy()), Promise.resolve(ctx.passkey().dispose())];
      if (!hostStopped) tasks.push(Promise.resolve(ctx.supervisor.stop()), Promise.resolve(ctx.shell().stop()));
      const outcome = await Promise.race([
        Promise.allSettled(tasks).then((res) => {
          for (const r of res) if (r.status === "rejected") ctx.log(`browser or passkey close on quit failed: ${String(r.reason)}`);
          hostStopped = true;
          return "closed" as const;
        }),
        timedOut,
      ]);
      clearTimeout(timer);
      if (outcome === "timeout") ctx.log(`browser or passkey close on quit took over ${PREVIEW_CLOSE_ON_QUIT_MS} ms; quitting anyway`);
      trace.mark("preview-destroy", outcome);
      try {
        if (!keepHost && !skipInstall) { await updater.installOnQuit(); trace.mark("update-install", "ok"); }
        else trace.mark("update-install", skipInstall ? "skipped:tcc" : "skipped");
      } catch (e) { ctx.log(`update install on quit failed: ${String(e)}`); trace.mark("update-install", "error"); }
      updater.dispose(); cleanupCrashpad(); previewClosed = true; trace.mark("app-exit", "code=0"); ctx.app.exit(0);
    })();
  }

  function registerBeforeQuit(): void {
    (ctx.app as MainQuitApp).on("before-quit", (event) => {
      const tcc = tccOf(event);
      if (tcc.isTccQuit) { fromTcc = true; skipInstall = true; }
      const updating = !fromTcc && ctx.isInstalled() && ctx.updater().isQuittingForUpdate();
      const trigger: QuitTraceTrigger = fromSignal ? "signal" : fromTcc ? "restart" : updating ? "update" : "user";
      const trace = ensureTrace(trigger);
      trace.mark("before-quit", `${ctx.supervisor.state.phase}${tcc.isTccQuit ? `:tcc(${tcc.source}:${tcc.cause ?? "tcc"})` : ""}`);
      if (hostStopped) return;
      event.preventDefault();
      if (!ctx.isInstalled()) ctx.abandonSubsystems();
      if (quitting && tcc.isTccQuit && awaitingConfirm) {
        gen += 1; awaitingConfirm = false;
        ctx.log("quit: macOS System Settings TCC restart preempted pending confirmation modal");
        trace.mark("confirm-quit", "skipped:tcc-preempt");
        void stopHostAndQuit(trace);
        return;
      }
      if (quitting || (ctx.supervisor.state.phase === "stopping" && !updating && !fromTcc)) return;
      quitting = true;
      ctx.onQuittingChange?.(true);
      const myGen = ++gen;
      const ask = !fromSignal && !fromTcc && !updating;
      fromSignal = false;
      void (async () => {
        if (ask) awaitingConfirm = true;
        const answer = await afterPopups(ctx, ask, () => myGen === gen, () => confirmQuit(ask));
        if (myGen !== gen) return;
        awaitingConfirm = false;
        trace.mark("confirm-quit", fromTcc ? "skipped:tcc" : answer);
        if (answer === "cancel") {
          ctx.log("quit: cancelled, work keeps running");
          return stays();
        }
        // macOS starts GOAT again after a permission change and does not wait for it.
        if (!fromTcc) showWindows = await ctx.putWindowsAway(ctx.appWindows);
        if (myGen !== gen) return;
        if (answer === "keep" && !(await sup.detachAndRelease())) {
          if (myGen !== gen) return;
          ctx.log("quit: the host did not detach; nothing stopped");
          bringBack();
          await showBoxOf(ctx, { type: "warning", message: desktopText("backgroundFailure"), detail: desktopText("backgroundFailureDetail"), buttons: [desktopText("ok")] });
          if (myGen !== gen) return;
          return stays();
        }
        if (myGen !== gen) return;
        await stopHostAndQuit(trace);
      })().catch((error: unknown) => { 
        ctx.log("quit: failed, GOAT stays open: " + String(error));
        return stays().catch((failed: unknown) => ctx.log("quit: the update was not called off: " + String(failed)));
      });
    });
    const quitNow = () => { fromSignal = true; ctx.app.quit(); };
    for (const s of ["SIGINT", "SIGTERM", "SIGHUP"] as const) onSig(s, quitNow);
    if (platform === "win32") (ctx.app as MainQuitApp).on("session-end", quitNow);
  }

  return { finishWillQuit, registerBeforeQuit, hasWaited: () => hostStopped, bringBack };
}
