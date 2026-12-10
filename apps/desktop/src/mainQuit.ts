import { app, dialog, type BrowserWindow } from "electron";
import type { DesktopPowerGuard } from "./app/DesktopPowerGuard.ts";
import { createQuitTrace, type QuitTrace, type QuitTraceTrigger } from "./app/quitTrace.ts";
import { desktopText } from "./i18n/desktopText.ts";
import type { HostSupervisor } from "./hostSupervisor.ts";
import { quitButtons, quitDialogText, quitPrompt } from "./quitPrompt.ts";

const PREVIEW_CLOSE_ON_QUIT_MS = 2_000;

export interface MainQuitContext {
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
}

export function createMainQuit(ctx: MainQuitContext): {
  finishWillQuit(event: Electron.Event): void;
  registerBeforeQuit(): void;
} {
  let previewClosedForQuit = false;
  let previewClosingForQuit = false;
  let hostStopped = false;
  let quitting = false;
  let keepHostOnOrdinaryQuit = false;
  let quitFromSignal = false;
  let activeTrace: QuitTrace | null = null;
  const ensureTrace = (trigger: QuitTraceTrigger): QuitTrace => {
    if (activeTrace === null) {
      activeTrace = createQuitTrace({ trigger, log: ctx.log });
    }
    return activeTrace;
  };

  async function confirmQuit(ask: boolean): Promise<"stop" | "keep" | "cancel"> {
    for (;;) {
      const asked = { pid: ctx.supervisor.state.pid, mode: ctx.supervisor.state.mode };
      const answer = await confirmQuitOnce(ask);
      if (ctx.supervisor.state.pid === asked.pid && ctx.supervisor.state.mode === asked.mode) return answer;
      if (answer === "cancel") return "cancel";
      ctx.log("quit: the host changed while asking; asking again");
    }
  }

  async function confirmQuitOnce(ask: boolean): Promise<"stop" | "keep" | "cancel"> {
    const ownedLive = ctx.supervisor.state.mode === "owned" && ctx.supervisor.state.pid !== null;
    const prompt = quitPrompt({
      ask,
      ownedLive,
      work: ask && ownedLive ? await ctx.supervisor.workStatus() : null,
    });
    if (prompt.kind === "none") return "stop";
    const options = {
      type: "question" as const,
      ...quitDialogText(prompt),
      buttons: quitButtons(),
      defaultId: 0,
      cancelId: 2,
    };
    const win = ctx.mainWindow();
    const { response } = await (win ? dialog.showMessageBox(win, options) : dialog.showMessageBox(options));
    return response === 0 ? "keep" : response === 1 ? "stop" : "cancel";
  }

  function finishWillQuit(event: Electron.Event): void {
    const trace = ensureTrace("user");
    trace.mark("will-quit", `${ctx.isInstalled()}:${previewClosedForQuit}`);
    if (!ctx.isInstalled()) {
      ctx.abandonSubsystems();
      ctx.backgroundThrottling.releaseAll();
      ctx.powerGuard.releaseAll();
      trace.mark("will-quit-done");
      return;
    }
    const updater = ctx.updater();
    updater.clearQuittingForUpdate();
    ctx.backgroundThrottling.releaseAll();
    ctx.cua().dispose();
    ctx.powerGuard.releaseAll();
    ctx.permissionDock().destroy();
    ctx.browserDownloads().dispose();
    ctx.macSnapShot().dispose();
    ctx.localPreview().revokeAll();
    ctx.desktopRuntime?.()?.dispose();
    if (previewClosedForQuit) {
      updater.dispose();
      return;
    }
    event.preventDefault();
    if (previewClosingForQuit) return;
    previewClosingForQuit = true;
    void (async () => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const timedOut = new Promise<"timeout">((resolveTimeout) => {
        timer = setTimeout(() => resolveTimeout("timeout"), PREVIEW_CLOSE_ON_QUIT_MS);
      });
      ctx.screenRelay().stop();
      const outcome = await Promise.race([
        Promise.allSettled([ctx.previewManager().destroy(), ctx.passkey().dispose()]).then((results) => {
          for (const result of results) {
            if (result.status === "rejected") ctx.log(`browser or passkey close on quit failed: ${String(result.reason)}`);
          }
          return "closed" as const;
        }),
        timedOut,
      ]);
      clearTimeout(timer);
      if (outcome === "timeout") ctx.log(`browser or passkey close on quit took over ${PREVIEW_CLOSE_ON_QUIT_MS} ms; quitting anyway`);
      trace.mark("preview-destroy", outcome);
      try {
        if (!keepHostOnOrdinaryQuit) {
          await updater.installOnQuit();
          trace.mark("update-install", "ok");
        } else {
          trace.mark("update-install", "skipped");
        }
      } catch (error) {
        ctx.log(`update install on quit failed: ${String(error)}`);
        trace.mark("update-install", "error");
      }
      updater.dispose();
      previewClosedForQuit = true;
      trace.mark("app-exit", "code=0");
      app.exit(0);
    })();
  }

  function registerBeforeQuit(): void {
    app.on("before-quit", (event) => {
      const trigger: QuitTraceTrigger = quitFromSignal
        ? "signal"
        : ctx.isInstalled() && ctx.updater().isQuittingForUpdate()
          ? "update"
          : "user";
      const trace = ensureTrace(trigger);
      trace.mark("before-quit", `${ctx.supervisor.state.phase}`);
      if (hostStopped) return;
      event.preventDefault();
      if (!ctx.isInstalled()) ctx.abandonSubsystems();
      if (quitting || (ctx.supervisor.state.phase === "stopping" && !(ctx.isInstalled() && ctx.updater().isQuittingForUpdate()))) return;
      quitting = true;
      const ask = !quitFromSignal && !(ctx.isInstalled() && ctx.updater().isQuittingForUpdate());
      quitFromSignal = false;
      void (async () => {
        const answer = await confirmQuit(ask);
        trace.mark("confirm-quit", answer);
        if (answer === "cancel") {
          ctx.log("quit: cancelled, work keeps running");
          quitting = false;
          activeTrace = null;
          // A swap helper may already wait for this app to exit: it must not swap under the app that keeps running.
          if (ctx.isInstalled()) await ctx.updater().cancelHandOff();
          quitFromSignal = false;
          return;
        }
        if (answer === "keep" && !(await ctx.supervisor.detachAndRelease())) {
          ctx.log("quit: the host did not detach; nothing stopped");
          const win = ctx.mainWindow();
          const failed = {
            type: "warning" as const,
            message: desktopText("backgroundFailure"),
            detail: desktopText("backgroundFailureDetail"),
            buttons: [desktopText("ok")],
          };
          await (win ? dialog.showMessageBox(win, failed) : dialog.showMessageBox(failed));
          quitting = false;
          activeTrace = null;
          if (ctx.isInstalled()) await ctx.updater().cancelHandOff();
          quitFromSignal = false;
          return;
        }
        const updating = ctx.isInstalled() && ctx.updater().isQuittingForUpdate();
        const retained = updating ? ctx.updater().preservedHost() : null;
        if (retained && (ctx.supervisor.state.mode !== "attached" || ctx.supervisor.state.pid !== retained.pid)) {
          quitting = false;
          activeTrace = null;
          await ctx.updater().cancelHandOff();
          ctx.log("quit: the retained host changed before the update; keeping the UI open");
          return;
        }
        // An ordinary quit may leave an external or newly detached host behind. Applying a
        // pending bundle at will-quit would bypass the staged target's compatibility proof.
        keepHostOnOrdinaryQuit = !updating && ctx.supervisor.state.mode === "attached";
        ctx.log(ctx.supervisor.state.mode === "attached" ? "quit: disconnecting from the host (it keeps running)" : "quit: stopping host group");
        if (ctx.isInstalled()) ctx.cua().dispose();
        ctx.powerGuard.releaseAll();
        const pid = ctx.supervisor.state.mode === "owned" ? ctx.supervisor.state.pid : null;
        await Promise.allSettled([
          ctx.supervisor.stop(),
          ...(ctx.isInstalled() ? [ctx.shell().stop(), ...(pid !== null && ctx.updater().isQuittingForUpdate() ? [ctx.updater().stopOwnedEngineGroups?.(ctx.dataDir, pid)] : [])] : []),
        ]);
        hostStopped = true;
        trace.mark("host-stop", "done");
        ctx.log("quit: host stopped or disconnected");
        app.quit();
      })();
    });
    const quitNow = () => { quitFromSignal = true; app.quit(); };
    for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) process.on(signal, quitNow);
    if (process.platform === "win32") app.on("session-end" as "will-quit", quitNow);
  }

  return { finishWillQuit, registerBeforeQuit };
}

