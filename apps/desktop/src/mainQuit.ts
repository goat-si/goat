import type { App, BrowserWindow, Dialog } from "electron";
import type { DesktopPowerGuard } from "./app/DesktopPowerGuard.ts";
import { createQuitTrace, type QuitTrace, type QuitTraceTrigger } from "./app/quitTrace.ts";
import { desktopText } from "./i18n/desktopText.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import type { MacTccQuitClassification } from "./macTccQuitFilter.ts";
import { quitButtons, quitDialogText, quitPrompt } from "./quitPrompt.ts";

const PREVIEW_CLOSE_ON_QUIT_MS = 2_000;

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
  readonly mainWindow: () => BrowserWindow | undefined;
  readonly powerGuard: DesktopPowerGuard;
  readonly backgroundThrottling: { releaseAll(): void };
  readonly updater: () => {
    clearQuittingForUpdate(): void;
    cancelHandOff(): Promise<void>;
    isQuittingForUpdate(): boolean;
    preservedHost(): { readonly pid: number } | null;
    stopOwnedEngineGroups?(dataDir: string | undefined, ownedPid: number): Promise<void>;
    dispose(): void;
    /** The downloaded version this quit would install, or null. */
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
  /** #7090: notifies the agent-tab host when quit begins or is cancelled so it fails fast without spawning hidden windows. */
  readonly onQuittingChange?: (quitting: boolean) => void;
}

export function createMainQuit(ctx: MainQuitContext): {
  finishWillQuit(event: Electron.Event): void;
  registerBeforeQuit(): void;
} {
  const platform = ctx.platform ?? process.platform;
  const onSig = ctx.onSignal ?? ((s: "SIGINT" | "SIGTERM" | "SIGHUP", fn: () => void) => { process.on(s, fn); });
  let previewClosed = false, previewClosing = false, hostStopped = false;
  let quitting = false, awaitingConfirm = false, gen = 0;
  let keepHost = false, skipInstall = false, fromSignal = false, fromTcc = false;
  let activeTrace: QuitTrace | null = null;
  const inst = ctx.isInstalled, sup = ctx.supervisor;
  const ensureTrace = (trigger: QuitTraceTrigger): QuitTrace =>
    (activeTrace ??= createQuitTrace({ trigger, log: ctx.log }));
  const tccOf = (e: Electron.Event): MacTccQuitClassification =>
    ctx.classifyMacTccQuit?.(e) ?? { isTccQuit: false, source: "none" };
  const reset = () => {
    quitting = awaitingConfirm = fromSignal = fromTcc = skipInstall = false;
    activeTrace = null;
    ctx.onQuittingChange?.(false);
  };
  const showBox = (opts: Electron.MessageBoxOptions) => {
    const win = ctx.mainWindow();
    return win ? ctx.dialog.showMessageBox(win, opts) : ctx.dialog.showMessageBox(opts);
  };

  async function confirmQuit(ask: boolean): Promise<"stop" | "keep" | "cancel"> {
    for (;;) {
      const { pid, mode } = sup.state;
      const ownedLive = mode === "owned" && pid !== null;
      const prompt = quitPrompt({ ask, ownedLive, work: ask && ownedLive ? await sup.workStatus() : null });
      const answer: "stop" | "keep" | "cancel" = prompt.kind === "none" ? "stop" : await showBox({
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
      reset();
      await ctx.updater().cancelHandOff();
      ctx.log("quit: the retained host changed before the update; keeping the UI open");
      return;
    }
    // A quit that installs an update takes an idle attached host of this app along: swapping only the app would leave
    // it behind. Work keeps it, and with it the installed app, until a later quit.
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
      trace.mark("will-quit-done"); return;
    }
    const updater = ctx.updater();
    updater.clearQuittingForUpdate();
    ctx.backgroundThrottling.releaseAll(); ctx.cua().dispose(); ctx.powerGuard.releaseAll();
    ctx.permissionDock().destroy(); ctx.browserDownloads().dispose(); ctx.macSnapShot().dispose();
    ctx.localPreview().revokeAll(); ctx.desktopRuntime?.()?.dispose();
    if (previewClosed) { updater.dispose(); return; }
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
      updater.dispose(); previewClosed = true; trace.mark("app-exit", "code=0"); ctx.app.exit(0);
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
        const answer = await confirmQuit(ask);
        if (myGen !== gen) return;
        awaitingConfirm = false;
        trace.mark("confirm-quit", fromTcc ? "skipped:tcc" : answer);
        if (answer === "cancel") {
          ctx.log("quit: cancelled, work keeps running"); reset();
          if (ctx.isInstalled()) await ctx.updater().cancelHandOff();
          return;
        }
        if (answer === "keep" && !(await sup.detachAndRelease())) {
          if (myGen !== gen) return;
          ctx.log("quit: the host did not detach; nothing stopped");
          await showBox({ type: "warning", message: desktopText("backgroundFailure"), detail: desktopText("backgroundFailureDetail"), buttons: [desktopText("ok")] });
          if (myGen !== gen) return;
          reset();
          if (inst()) await ctx.updater().cancelHandOff();
          return;
        }
        if (myGen !== gen) return;
        await stopHostAndQuit(trace);
      })();
    });
    const quitNow = () => { fromSignal = true; ctx.app.quit(); };
    for (const s of ["SIGINT", "SIGTERM", "SIGHUP"] as const) onSig(s, quitNow);
    if (platform === "win32") (ctx.app as MainQuitApp).on("session-end", quitNow);
  }

  return { finishWillQuit, registerBeforeQuit };
}
