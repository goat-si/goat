// Bench mode, main.ts's side (Part 14 P14-0), kept out of main.ts. The ademark harness measures the packaged app with no
// debugger through marks the app writes to the harness's FIFO or pipe (desktopBench.ts). startMainBench returns null
// unless a GOAT2_BENCH* variable is set, and main.ts's every bench call is bench?.x(...): a normal launch loads none of
// desktopBench.ts and runs nothing for it.
//
// With a bench variable set, desktopBench.ts loads with import() and nothing waits for it (main.ts's ready handler holds
// the first window only for the subsystem chunk): each use chains on that load, marks with the event's own time, so no
// mark or renderer report is lost or late however the load races the first window. Once the load settled with bench
// mode refused, pages are no longer told to install the probe. The host's environment loses every GOAT2_BENCH* variable.
import { app, BrowserWindow } from "electron";
import { homedir, userInfo } from "node:os";
import { DESKTOP_BUILD_CHANNELS, desktopChannelIdentity, resolveDesktopDataDir } from "../app/desktopChannel.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { BenchWindowPort, DesktopBench } from "./desktopBench.ts";
import { liveHostPidOf } from "./liveHost.ts";

export interface MainBench {
  /** goat2:host-info's extra field: the page's preload installs its probe (bench/benchProbe.ts), unless refused. */
  hostInfo(): { readonly bench?: true };
  /**
   * goat2:bench-renderer: taken only from a trusted top frame (main.ts trustedInvoke), passed on once bench mode is on.
   * The app window that sends the first trusted report (the first window's "usable") is the one the scenario drives.
   */
  report(event: Electron.IpcMainEvent, payload: unknown, trusted: (event: Electron.IpcMainEvent) => boolean): void;
}

/** The bench driver's view of an app window: its id, the preload command channel and real input events. */
export function benchWindowPort(win: BrowserWindow): BenchWindowPort {
  return {
    id: win.webContents.id,
    isDestroyed: () => win.isDestroyed() || win.webContents.isDestroyed(),
    send: (command) => win.webContents.send(IPC_CHANNELS.BENCH_COMMAND, command),
    sendInput: (event) => win.webContents.sendInputEvent(event),
  };
}

export function startMainBench(
  env: NodeJS.ProcessEnv,
  hostEnv: NodeJS.ProcessEnv,
  log: (line: string) => void,
): MainBench | null {
  if (!Object.keys(env).some((name) => name.startsWith("GOAT2_BENCH"))) return null;
  for (const name of Object.keys(hostEnv)) if (name.startsWith("GOAT2_BENCH")) delete hostEnv[name];
  // Read now, before this app starts a host of its own into GOAT2_DATA_DIR: a host already serving it is someone's GOAT.
  const dataDir = env.GOAT2_DATA_DIR;
  const hostBefore = dataDir === undefined || dataDir === "" ? null : liveHostPidOf(dataDir);
  let settled = false;
  let bench: DesktopBench | null = null;
  const loading: Promise<DesktopBench | null> = import("./desktopBench.ts").then(
    (module) => {
      bench = module.startDesktopBench(env, {
      defaultDataDirs: defaultDataDirs(),
      liveHostPid: () => hostBefore,
      platform: process.platform,
      log,
      ports: {
        now: () => process.hrtime.bigint(),
        pid: process.pid,
        uptimeMs: () => process.uptime() * 1000,
        appMetrics: () => app.getAppMetrics().map((m) => ({ workingSetKb: m.memory.workingSetSize, cpuPct: m.cpu.percentCPUUsage })),
        setTimer: (run, ms) => void setTimeout(run, ms),
      },
      });
      settled = true;
      return bench;
    },
    (error: unknown) => {
      settled = true;
      log("bench: failed to load: " + String(error));
      return null;
    },
  );
  // The app's first window: its ready-to-show is marked with the event's own time (BrowserWindow events, no main.ts hook).
  app.once("browser-window-created", (_event, win) => {
    win.once("ready-to-show", () => {
      const at = process.hrtime.bigint();
      void loading.then((loaded) => loaded?.mark("ready-to-show", {}, at));
    });
  });
  let attached = false;
  return {
    hostInfo: () => (settled && bench === null ? {} : { bench: true }),
    report(event, payload, trusted) {
      if (!trusted(event)) return;
      const senderId = event.sender.id;
      const win = attached ? null : BrowserWindow.fromWebContents(event.sender);
      if (win !== null) attached = true;
      void loading.then((loaded) => {
        if (win !== null) loaded?.attachWindow(benchWindowPort(win));
        loaded?.rendererReport(senderId, payload);
      });
    },
  };
}

/** Every channel's own data folder, under this process' HOME and under the account's home: bench mode refuses them all. */
function defaultDataDirs(): string[] {
  const homes = new Set([homedir(), userInfo().homedir]);
  return [...homes].flatMap((home) => DESKTOP_BUILD_CHANNELS.map((c) => resolveDesktopDataDir(desktopChannelIdentity(c), {}, home)));
}

