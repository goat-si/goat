// The first window can open before the benchmark module loads. Queue reports and capture
// ready-to-show at the event so the import delay does not skew the measurement.
import { app, BrowserWindow } from "electron";
import { homedir, userInfo } from "node:os";
import { defaultDataDirs } from "../app/desktopChannel.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { BenchWindowPort, DesktopBench } from "./desktopBench.ts";
import { liveHostPidOf } from "./liveHost.ts";

export interface MainBench {
  /** goat2:host-info's extra field: the page's preload installs its probe (bench/benchProbe.ts), unless refused. */
  hostInfo(): { readonly bench?: true };
  // The first trusted report selects the window that receives input.
  report(event: Electron.IpcMainEvent, payload: unknown, trusted: (event: Electron.IpcMainEvent) => boolean): void;
}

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
      defaultDataDirs: defaultDataDirs(env, homedir(), userInfo().homedir),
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
