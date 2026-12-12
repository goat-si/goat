// Bench mode, main.ts's side (Part 14 P14-0), kept out of main.ts. The ademark harness measures the packaged app with no
// debugger through marks the app writes to the harness's FIFO or pipe (desktopBench.ts). startMainBench returns null
// unless GOAT2_BENCH or GOAT2_BENCH_MARKS is set, and main.ts's every bench call is bench?.x(...): a normal launch
// loads none of desktopBench.ts and runs nothing for it.
//
// With a bench variable set, desktopBench.ts loads with import() and nothing waits for it (main.ts's ready handler holds
// the first window only for the subsystem chunk): each use chains on that load with the event's own time, so no mark is
// lost or late however the load races the first window. The host's environment loses every GOAT2_BENCH* variable.
import { app, type BrowserWindow } from "electron";
import { homedir } from "node:os";
import { type DesktopChannelIdentity, resolveDesktopDataDir } from "../app/desktopChannel.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { BenchWindowPort, DesktopBench } from "./desktopBench.ts";

export interface MainBench {
  /** An app window. The first one is the one the scenario drives, and its ready-to-show is marked. */
  watchWindow(win: BrowserWindow): void;
  /** goat2:host-info's extra field: the page's preload installs its probe (bench/benchProbe.ts). */
  hostInfo(): { readonly bench: true };
  /** goat2:bench-renderer: taken only from a trusted top frame (main.ts trustedInvoke), once bench mode is on. */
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
  channel: DesktopChannelIdentity,
  log: (line: string) => void,
): MainBench | null {
  if (env.GOAT2_BENCH === undefined && env.GOAT2_BENCH_MARKS === undefined) return null;
  for (const name of Object.keys(hostEnv)) if (name.startsWith("GOAT2_BENCH")) delete hostEnv[name];
  let bench: DesktopBench | null = null;
  const loading: Promise<DesktopBench | null> = import("./desktopBench.ts").then(
    (module) => (bench = module.startDesktopBench(env, {
      defaultDataDir: resolveDesktopDataDir(channel, {}, homedir()),
      platform: process.platform,
      log,
      ports: {
        now: () => process.hrtime.bigint(),
        pid: process.pid,
        uptimeMs: () => process.uptime() * 1000,
        appMetrics: () => app.getAppMetrics().map((m) => ({ workingSetKb: m.memory.workingSetSize, cpuPct: m.cpu.percentCPUUsage })),
        setTimer: (run, ms) => void setTimeout(run, ms),
      },
    })),
    (error: unknown) => {
      log("bench: failed to load: " + String(error));
      return null;
    },
  );
  let watched = false;
  return {
    watchWindow(win) {
      if (watched) return;
      watched = true;
      void loading.then((loaded) => loaded?.attachWindow(benchWindowPort(win)));
      win.once("ready-to-show", () => {
        const at = process.hrtime.bigint();
        void loading.then((loaded) => loaded?.mark("ready-to-show", {}, at));
      });
    },
    hostInfo: () => ({ bench: true }),
    report(event, payload, trusted) {
      if (bench !== null && trusted(event)) bench.rendererReport(event.sender.id, payload);
    },
  };
}

