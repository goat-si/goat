// Desktop renderer idle CPU (Q5 goat2_ts_web_perf, docs/lanes/goat2_ts_web_perf.md): starts the Electron app under Xvfb
// against a real goat2-host on a scratch data dir (never ~/.goat2*; its own port; its own Pen home inside the data dir, so it
// joins no fleet), waits for it to settle, then samples the CPU time of every process in the app's tree over a window
// with no work running. Linux only (/proc). Processes are classified by Chromium's --type flag, read here and never printed.
//
// Usage: node scripts/desktop-idle-cpu.ts [--seconds 60] [--warmup 30] [--no-build]
// Needs: target/debug/goat2-host (cargo build -p goat2-host --bins), xvfb-run, pnpm install done.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const repo = resolve(import.meta.dirname, "..");
const args = process.argv.slice(2);
const flag = (name: string, fallback: number) => { const i = args.indexOf(name); return i >= 0 ? Number(args[i + 1]) : fallback; };
const SECONDS = flag("--seconds", 60);
const WARMUP = flag("--warmup", 30);
const scratch = join(homedir(), ".cache/goat2/scratch/goat2_ts_web_perf/desktop-idle");
const hostBin = join(repo, "target/debug/goat2-host");
const webDist = join(scratch, "web-dist");
const dataDir = join(scratch, "data");

if (process.platform !== "linux") throw new Error("desktop-idle-cpu: Linux only (/proc)");
if (!existsSync(hostBin)) throw new Error("desktop-idle-cpu: no " + hostBin + "; run cargo build -p goat2-host --bins");
execFileSync(join(repo, "scripts/disk-preflight.sh"), { stdio: "inherit" });
// Scratch is overwritten, never accumulated (AGENTS.md section 2); the web build is kept for --no-build.
rmSync(dataDir, { recursive: true, force: true });
mkdirSync(dataDir, { recursive: true });
if (!args.includes("--no-build")) {
  execFileSync("pnpm", ["--filter", "@goat2/web", "exec", "vite", "build", "--outDir", webDist, "--emptyOutDir"], { cwd: repo, stdio: ["ignore", "ignore", "inherit"] });
  execFileSync("pnpm", ["--filter", "@goat2/desktop", "run", "build"], { cwd: repo, stdio: ["ignore", "ignore", "inherit"] });
}

const port = await new Promise<number>((done) => { const s = createServer().listen(0, "127.0.0.1", () => { const p = (s.address() as { port: number }).port; s.close(() => done(p)); }); });
// A minimal environment named here: nothing of the GOAT host this script may run under (AGENTS.md self-hosting rules).
const env: Record<string, string> = {
  PATH: process.env.PATH ?? "/usr/bin:/bin", HOME: homedir(), LANG: "en_US.UTF-8",
  GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: String(port), GOAT2_WEB_DIST: webDist, GOAT2_HOST_BIN: hostBin, GOAT2_OFFLINE: "1",
};
const electron = join(repo, "apps/desktop/node_modules/.bin/electron");
const debugPort = await new Promise<number>((done) => { const s = createServer().listen(0, "127.0.0.1", () => { const p = (s.address() as { port: number }).port; s.close(() => done(p)); }); });
const app = spawn("xvfb-run", ["-a", "-s", "-screen 0 1600x1000x24", electron, join(repo, "apps/desktop"), "--no-sandbox", "--remote-debugging-port=" + debugPort], { env, detached: true, stdio: "ignore" });
const stopAll = () => { try { process.kill(-(app.pid ?? 0), "SIGTERM"); } catch { /* gone */ } };
process.on("exit", stopAll);
process.on("SIGINT", () => { stopAll(); process.exit(130); });

const CLK_TCK = Number(execFileSync("getconf", ["CLK_TCK"]).toString().trim()) || 100;
type Proc = { pid: number; ppid: number; comm: string; ticks: number };
function processes(): Map<number, Proc> {
  const out = new Map<number, Proc>();
  for (const name of readdirSync("/proc")) {
    if (!/^\d+$/.test(name)) continue;
    try {
      const stat = readFileSync("/proc/" + name + "/stat", "utf8");
      const close = stat.lastIndexOf(")");
      const comm = stat.slice(stat.indexOf("(") + 1, close);
      const fields = stat.slice(close + 2).split(" ");
      out.set(Number(name), { pid: Number(name), ppid: Number(fields[1]), comm, ticks: Number(fields[11]) + Number(fields[12]) });
    } catch { /* exited */ }
  }
  return out;
}
function tree(root: number, all: Map<number, Proc>): Proc[] {
  const kids = new Map<number, Proc[]>();
  for (const p of all.values()) { const list = kids.get(p.ppid) ?? []; list.push(p); kids.set(p.ppid, list); }
  const found: Proc[] = [];
  const walk = (pid: number) => { for (const k of kids.get(pid) ?? []) { found.push(k); walk(k.pid); } };
  walk(root);
  return found;
}
/** renderer / gpu / utility / zygote / browser (Electron main) / host / xvfb / other, from the comm and the --type flag. */
function kind(p: Proc): string {
  if (p.comm.startsWith("goat2-host")) return "host";
  if (p.comm === "Xvfb") return "xvfb";
  let argv = "";
  try { argv = readFileSync("/proc/" + p.pid + "/cmdline", "utf8"); } catch { return "other"; }
  const type = /--type=([a-z-]+)/.exec(argv)?.[1];
  if (type === "renderer") return "renderer";
  if (type === "gpu-process") return "gpu";
  if (type === "utility") return "utility";
  if (type === "zygote") return "zygote";
  if (p.comm === "electron" || /electron/.test(argv.split("\0")[0] ?? "")) return "browser";
  return "other";
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
// Wait for the host to answer, then the warm-up (first paint, first card fetch, lazy chunks).
const healthDeadline = Date.now() + 120_000;
for (;;) {
  try { const r = await fetch("http://127.0.0.1:" + port + "/health"); if (r.ok) break; } catch { /* not yet */ }
  if (Date.now() > healthDeadline) { stopAll(); throw new Error("desktop-idle-cpu: the host did not answer /health in 120 s"); }
  await sleep(500);
}
await sleep(WARMUP * 1000);
// What the window shows (DevTools target list: the page's URL and title), so a blank or error window cannot pass as idle.
const pages = (await (await fetch("http://127.0.0.1:" + debugPort + "/json/list")).json()) as Array<{ type: string; url: string; title: string }>;
const shown = pages.filter((t) => t.type === "page").map((t) => ({ url: t.url.split("?")[0], title: t.title }));
const before = tree(app.pid ?? 0, processes());
const kinds = new Map(before.map((p) => [p.pid, kind(p)]));
const start = Date.now();
await sleep(SECONDS * 1000);
const elapsed = (Date.now() - start) / 1000;
const after = processes();
const byKind: Record<string, { processes: number; cpuPercent: number }> = {};
for (const p of before) {
  const now = after.get(p.pid);
  if (!now) continue;
  const k = kinds.get(p.pid) ?? "other";
  const entry = byKind[k] ?? { processes: 0, cpuPercent: 0 };
  entry.processes++;
  entry.cpuPercent += ((now.ticks - p.ticks) / CLK_TCK) / elapsed * 100;
  byKind[k] = entry;
}
for (const e of Object.values(byKind)) e.cpuPercent = Math.round(e.cpuPercent * 100) / 100;
const appTotal = Object.entries(byKind).filter(([k]) => k !== "xvfb" && k !== "host").reduce((n, [, e]) => n + e.cpuPercent, 0);
console.log("DESKTOP_IDLE " + JSON.stringify({ seconds: Math.round(elapsed), warmup: WARMUP, pages: shown, appCpuPercent: Math.round(appTotal * 100) / 100, byKind }));
if (!byKind.renderer) { stopAll(); throw new Error("desktop-idle-cpu: no renderer process found (the window did not open)"); }
stopAll();

