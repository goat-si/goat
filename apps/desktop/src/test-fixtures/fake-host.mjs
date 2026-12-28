// Fake goat2-host for hostSupervisor tests. Behaviour comes from env:
//   GOAT2_HOST_PORT   port for GET /health; 0 binds a free port, and the start line and host.json carry the bound one
//   FAKE_HOST_PIDS    file the host appends "<role> <pid>" lines to
//   FAKE_HOST_MODE    comma list: crash-on-request, exit-clean-on-request, exit-now, exit-clean, ignore-term,
//                     grandchild
//   mode crash-on-request / exit-clean-on-request  exit with code 1 / 0 once FAKE_HOST_EXIT_DIR/<pid> exists: the test
//                     writes it for the exact host it saw ready, so a replacement host never exits on its own
//   mode grandchild   start an agent in the host's group that ignores SIGTERM; the agent appends "agent <pid>" itself
//                     once its handler is installed, so a test that waited for that line knows SIGTERM is ignored
//   FAKE_HOST_ANNOUNCE_DELAY_MS  print the start line this late (slow host start)
//   FAKE_HOST_HEALTH_STATUS      status /health answers with (default 200)
//   FAKE_HOST_HEALTH_DELAY_MS    /health answers 503 until this long after start
//   FAKE_HOST_HEALTH_UNTIL_MS    /health answers 200 only until this long after start, then 503
//   FAKE_HOST_HEALTH_GATE        /health answers 503 until this file exists (the test opens it)
//   mode health-redirect         /health answers 302 to /ok, which answers 200
//   mode no-announce             never print the start line
//   mode already-running         exit 75 at once (goat2-host: another host serves the data dir)
//   FAKE_HOST_HOLDER_PID         with already-running: exit 75 only while this pid is alive
//   GOAT2_DATA_DIR    when set, write <dir>/host.json as goat2-host does (pid, port, generation,
//                     token, instance, owner from GOAT2_HOST_OWNER, version from FAKE_HOST_VERSION)
//                     before the start line, answer /health with {pid, instance, generation}, and
//                     remove host.json on SIGTERM
//   FAKE_HOST_LEGACY=1      write host.json as a goat2-host from before R-L (no instance, owner,
//                           version) with pgid and the leader identity from ps
//                           (FAKE_HOST_NO_IDENTITY=1 leaves the identity out)
//   FAKE_HOST_NO_TOKEN=1    host.json without a token
//   FAKE_HOST_NO_OWNER=1    host.json without an owner
//   FAKE_HOST_PGID          pgid written to host.json (default: the pid; 0 = Windows shape)
//   FAKE_HOST_DETACH_DELAY_MS   POST /lifecycle/detach answers this late
//   FAKE_HOST_LIFECYCLE_DELAY_MS GET /lifecycle answers this late
//   FAKE_HOST_STOP_DETACHES_SILENTLY=1  stop-if-owned: the host detaches itself instead (owner
//                                       service) and the reply is lost (connection dropped)
//   FAKE_HOST_DETACH_THEN_EXIT=1        detach answers 200, then host.json goes and the host exits
//   FAKE_HOST_STOP_DROPS=1              stop-if-owned: the connection drops, nothing changes
//   FAKE_HOST_EOF_STOPS=1               stdin closing is an owned stop (as goat2-host): unless
//                                       detached, remove host.json and exit
//   FAKE_HOST_NO_RECORD=1               never writes host.json (a host stuck before it serves)
//   FAKE_HOST_HEALTH_OWNER  owner /health answers (default: host.json's current owner, else app)
//   mode health-other-instance   /health names another instance than host.json
//   FAKE_HOST_BUSY          GET /lifecycle answers this many busy threads (token required);
//                           POST /lifecycle/detach rewrites host.json owner to service
//   FAKE_HOST_BUSY_FILE     when set, the busy count is read from this file on every request
//   GOAT2_APP_OWNER_ID      as goat2-host: an app-owned host records ownerId, startedAtMs and
//                           dataDir in host.json and /health, and appends its start to
//                           <dir>/server-owner.log (FAKE_HOST_OWNER_LOG=skip leaves the log alone)
//   FAKE_HOST_HEALTH_DATA_DIR  dataDir /health reports instead of the real one
//   POST /lifecycle/stop-if-idle  as goat2-host: 409 when detached or busy, else 200 and exit; with
//                             x-goat-explicit-stop: 1 a detached host accepts it too, for this instance only
//   FAKE_HOST_NO_EXPLICIT_STOP=1  ignores that header, as goat2-host before nightly.20261224.4
//   FAKE_HOST_STOP_IDLE_BUSY  stop-if-idle answers 409 busy with this count (work started after the
//                             app's proof saw none)
//   POST /lifecycle/stop      as goat2-host: accepted in every state; FAKE_HOST_STOP_LOG appends a line per request
//   FAKE_HOST_INSTALLING=1    /lifecycle/stop is refused when nobody watches (x-goat-unattended), as goat2-host while it installs
//   FAKE_HOST_HEALTH_FAIL_AFTER_READY=1  the second /health request gets no answer (a loaded machine)
//   FAKE_HOST_STOP_REPLY_LOST=1  /lifecycle/stop is accepted but its connection drops
//   FAKE_HOST_IDENTITY        identity written to an app-owned host.json instead of the real one
//   FAKE_HOST_STOP_IDLE_LOG   append a line for every stop-if-idle request
//   FAKE_HOST_LIFECYCLE_LOG   append a line for every lifecycle status request
//   FAKE_HOST_ENV_LOG         write the allocator variables this host received (JSON) to this file
//   FAKE_HOST_ENGINE=1        start an engine in its own process group that ignores SIGTERM (as goat2-host starts
//                             codex), record it in host.json engineGroups with its leader identity (the engine logs
//                             "engine <pid>" itself once its SIGTERM handler is installed); the clean stop paths
//                             (SIGTERM, stop-if-owned) end it before host.json goes
//   FAKE_HOST_STOP_HANGS=1    stop-if-owned answers 200 and then never exits (a shutdown still running when the
//                             app's grace ends)
import { execFileSync, spawn } from "node:child_process";
import { appendFileSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

const modes = new Set((process.env.FAKE_HOST_MODE ?? "").split(",").filter(Boolean));
/** The port /health listens on: GOAT2_HOST_PORT, or the one the system picked for 0 once listening. */
let port = Number(process.env.GOAT2_HOST_PORT ?? 0);
const record = (role, pid) => {
  if (process.env.FAKE_HOST_PIDS) appendFileSync(process.env.FAKE_HOST_PIDS, `${role} ${pid}\n`);
};
/** A child that ignores SIGTERM and appends "<role> <pid>" to FAKE_HOST_PIDS only after its handler is installed. */
const sigtermIgnoringChild = (role) => [
  "-e",
  `process.on('SIGTERM', () => {}); if (process.env.FAKE_HOST_PIDS) require('node:fs').appendFileSync(process.env.FAKE_HOST_PIDS, '${role} ' + process.pid + '\\n'); setInterval(() => {}, 1000);`,
];
record("host", process.pid);
if (process.env.FAKE_HOST_ENV_LOG) {
  const names = ["MallocSpaceEfficient", "MallocNanoZone", "GOAT2_HOST_MALLOC_ENV"];
  writeFileSync(process.env.FAKE_HOST_ENV_LOG, JSON.stringify(Object.fromEntries(names.map((n) => [n, process.env[n] ?? null]))));
}
if (modes.has("exit-now")) process.exit(3);
if (modes.has("already-running")) {
  const holder = Number(process.env.FAKE_HOST_HOLDER_PID ?? 0);
  let held = holder === 0;
  if (!held) {
    try {
      process.kill(holder, 0);
      held = true;
    } catch {}
  }
  if (held) process.exit(75);
}
if (modes.has("exit-clean")) process.exit(0);
// As goat2-host's process_identity: fixed locale and time zone, whatever this host's own.
const identityOf = (pid) =>
  execFileSync("ps", ["-o", "lstart=", "-o", "comm=", "-p", String(pid)], { encoding: "utf8", env: { ...process.env, LC_ALL: "C", TZ: "UTC" } }).trim();
let engine = null;
if (process.env.FAKE_HOST_ENGINE === "1") {
  engine = spawn(process.execPath, sigtermIgnoringChild("engine"), { stdio: "ignore", detached: true });
  engine.unref();
}
const endEngine = () => {
  try {
    if (engine !== null) process.kill(-engine.pid, "SIGKILL");
  } catch {}
};
const dataDir = process.env.GOAT2_DATA_DIR;
const instance = `fake-${process.pid}-${Date.now()}`;
const generation = Number(process.env.FAKE_HOST_GENERATION ?? 1);
const hostJson = dataDir ? join(dataDir, "host.json") : null;
const appOwnerId = (process.env.GOAT2_HOST_OWNER ?? "app") === "app" ? (process.env.GOAT2_APP_OWNER_ID ?? "") : "";
const busyNow = () =>
  process.env.FAKE_HOST_BUSY_FILE ? Number(readFileSync(process.env.FAKE_HOST_BUSY_FILE, "utf8")) : Number(process.env.FAKE_HOST_BUSY ?? 0);
// The host's own view of its record, kept in memory as goat2-host keeps its ownership: a record the
// app cannot read (a test makes it unreadable) does not change what the host decides.
let lastRecord = null;
function currentRecord() {
  try {
    lastRecord = JSON.parse(readFileSync(hostJson, "utf8"));
  } catch {}
  return lastRecord;
}
if (modes.has("ignore-term")) process.on("SIGTERM", () => {});
else if (hostJson)
  process.on("SIGTERM", () => {
    endEngine();
    try {
      if (JSON.parse(readFileSync(hostJson, "utf8")).instance === instance) rmSync(hostJson);
    } catch {}
    process.exit(0);
  });
if (modes.has("grandchild")) {
  // Stands in for a codex app-server the host started: same group, ignores SIGTERM.
  spawn(process.execPath, sigtermIgnoringChild("agent"), { stdio: "ignore" });
}
const startedAt = Date.now();
let stopping = false;
let releasedForUpdate = false;
let announced = false;
let healthyAnswers = 0;
if (process.env.FAKE_HOST_EOF_STOPS === "1" && hostJson) {
  process.stdin.on("end", () => {
    let owner = "app";
    try {
      owner = currentRecord()?.owner ?? "app";
    } catch {}
    if (owner === "service" || releasedForUpdate) return; // detached: the app going does not end it
    stopping = true;
    try {
      if (JSON.parse(readFileSync(hostJson, "utf8")).instance === instance) rmSync(hostJson);
    } catch {}
    process.exit(0);
  });
  process.stdin.resume();
}
const healthStatus = Number(process.env.FAKE_HOST_HEALTH_STATUS ?? 200);
const healthDelay = Number(process.env.FAKE_HOST_HEALTH_DELAY_MS ?? 0);
const healthUntil = Number(process.env.FAKE_HOST_HEALTH_UNTIL_MS ?? Infinity);
const server = createServer((req, res) => {
  if (req.url === "/ok") return void res.writeHead(200).end();
  if (req.url?.startsWith("/lifecycle") && hostJson) {
    const record = currentRecord();
    if (record === null) return void res.writeHead(503).end();
    if (req.headers.authorization !== `Bearer ${record.token}`) return void res.writeHead(401).end();
    if (req.method === "GET" && req.url === "/lifecycle") {
      if (process.env.FAKE_HOST_LIFECYCLE_LOG) appendFileSync(process.env.FAKE_HOST_LIFECYCLE_LOG, "status\n");
      return void setTimeout(() => {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ busyThreads: busyNow(), detached: record.owner === "service", stopping }));
      }, Number(process.env.FAKE_HOST_LIFECYCLE_DELAY_MS ?? 0));
    }
    if (req.method === "POST" && req.url === "/lifecycle/release-for-update") {
      if (record.instance !== req.headers["x-goat-host-instance"] || record.owner !== "app" || stopping) return void res.writeHead(409).end();
      releasedForUpdate = true;
      return void res.writeHead(200).end();
    }
    if (req.method === "POST" && req.url === "/lifecycle/detach") {
      if (stopping) {
        res.writeHead(409, { "content-type": "application/json" });
        return void res.end(JSON.stringify({ refused: "stopping" }));
      }
      return void setTimeout(() => {
        const thenExit = process.env.FAKE_HOST_DETACH_THEN_EXIT === "1";
        if (thenExit) {
          // The record is already gone when the answer is read.
          try {
            rmSync(hostJson);
          } catch {}
        } else {
          lastRecord = { ...record, owner: "service" };
          writeFileSync(hostJson, JSON.stringify(lastRecord), { mode: 0o600 });
        }
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ detached: true, owner: "service" }), () => {
          if (thenExit) setTimeout(() => process.exit(0), 10);
        });
      }, Number(process.env.FAKE_HOST_DETACH_DELAY_MS ?? 0));
    }
    if (req.method === "POST" && req.url === "/lifecycle/stop-if-idle") {
      const explicit = req.headers["x-goat-explicit-stop"] === "1" && process.env.FAKE_HOST_NO_EXPLICIT_STOP !== "1";
      if (process.env.FAKE_HOST_STOP_IDLE_LOG) appendFileSync(process.env.FAKE_HOST_STOP_IDLE_LOG, explicit ? "explicit stop\n" : "stop\n");
      // As goat2-host: decided under one state, refused when detached or busy.
      const refuse = (body) => {
        res.writeHead(409, { "content-type": "application/json" });
        res.end(JSON.stringify(body));
      };
      if (explicit && req.headers["x-goat-host-instance"] !== record.instance) return void refuse({ refused: "other_instance" });
      if (record.owner === "service" && !explicit) return void refuse({ refused: "detached" });
      if (stopping) return void refuse({ refused: "stopping" });
      const busy = busyNow();
      if (process.env.FAKE_HOST_STOP_IDLE_BUSY) return void refuse({ refused: "busy", busyThreads: Number(process.env.FAKE_HOST_STOP_IDLE_BUSY) });
      if (busy > 0) return void refuse({ refused: "busy", busyThreads: busy });
      stopping = true;
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ stopping: true }));
      return void setTimeout(() => {
        try {
          if (JSON.parse(readFileSync(hostJson, "utf8")).instance === instance) rmSync(hostJson);
        } catch {}
        process.exit(0);
      }, 50);
    }
    if (req.method === "POST" && req.url === "/lifecycle/stop") {
      // As goat2-host's explicit stop: accepted in every state, also with work running.
      if (process.env.FAKE_HOST_INSTALLING === "1" && req.headers["x-goat-unattended"] === "1") {
        res.writeHead(409, { "content-type": "application/json" });
        return void res.end(JSON.stringify({ refused: "installing" }));
      }
      if (process.env.FAKE_HOST_STOP_LOG) appendFileSync(process.env.FAKE_HOST_STOP_LOG, "stop\n");
      stopping = true;
      releasedForUpdate = false;
      if (process.env.FAKE_HOST_STOP_REPLY_LOST === "1") {
        req.socket.destroy();
        return void setTimeout(() => process.exit(0), 400);
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ stopping: true }));
      return void setTimeout(() => {
        endEngine();
        try {
          if (JSON.parse(readFileSync(hostJson, "utf8")).instance === instance) rmSync(hostJson);
        } catch {}
        process.exit(0);
      }, 50);
    }
    if (req.method === "POST" && req.url === "/lifecycle/stop-if-owned") {
      if (process.env.FAKE_HOST_STOP_DROPS === "1") return void req.socket.destroy();
      if (process.env.FAKE_HOST_STOP_DETACHES_SILENTLY === "1") {
        writeFileSync(hostJson, JSON.stringify({ ...record, owner: "service" }), { mode: 0o600 });
        return void req.socket.destroy();
      }
      // As goat2-host: refused once detached; otherwise it shuts itself down.
      if (record.owner === "service" || releasedForUpdate) {
        res.writeHead(409, { "content-type": "application/json" });
        return void res.end(JSON.stringify({ refused: "detached" }));
      }
      stopping = true;
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ stopping: true }));
      if (process.env.FAKE_HOST_STOP_HANGS === "1") return;
      return void setTimeout(() => {
        endEngine();
        try {
          if (JSON.parse(readFileSync(hostJson, "utf8")).instance === instance) rmSync(hostJson);
        } catch {}
        process.exit(0);
      }, 50);
    }
    return void res.writeHead(404).end();
  }
  if (req.url !== "/health") return void res.writeHead(404).end();
  if (modes.has("health-redirect")) return void res.writeHead(302, { location: "/ok" }).end();
  if (process.env.FAKE_HOST_HEALTH_FAIL_AFTER_READY === "1" && announced && (healthyAnswers += 1) === 2) return void req.socket.destroy();
  const age = Date.now() - startedAt;
  const gated = process.env.FAKE_HOST_HEALTH_GATE !== undefined && !existsSync(process.env.FAKE_HOST_HEALTH_GATE);
  const status = gated || age < healthDelay || age >= healthUntil ? 503 : healthStatus;
  if (status === 200 && hostJson) {
    res.writeHead(200, { "content-type": "application/json" });
    const answered = modes.has("health-other-instance") ? "someone-else" : instance;
    let owner = process.env.FAKE_HOST_HEALTH_OWNER;
    if (owner === undefined) {
      try {
        owner = JSON.parse(readFileSync(hostJson, "utf8")).owner ?? "app";
      } catch {
        owner = "app";
      }
    }
    const health = { ok: true, version: process.env.FAKE_HOST_VERSION ?? "0.0.0", desktopHostCompatibility: "test-epoch", pid: process.pid, instance: answered, generation, owner, pgid: Number(process.env.FAKE_HOST_PGID ?? process.pid) };
    if (appOwnerId !== "") {
      Object.assign(health, { ownerId: appOwnerId, startedAtMs: startedAt, dataDir: process.env.FAKE_HOST_HEALTH_DATA_DIR ?? dataDir });
    }
    return void res.end(JSON.stringify(health));
  }
  res.writeHead(status).end();
});
server.listen(port, "127.0.0.1", () => {
  port = server.address().port;
  console.log("booting");
  if (hostJson && process.env.FAKE_HOST_NO_RECORD !== "1") {
    const legacy = process.env.FAKE_HOST_LEGACY === "1";
    const record = { pid: process.pid, pgid: Number(process.env.FAKE_HOST_PGID ?? process.pid), port, generation };
    if (engine !== null) record.engineGroups = [{ pgid: engine.pid, identity: identityOf(engine.pid) }];
    if (process.env.FAKE_HOST_NO_TOKEN !== "1") record.token = `fake-token-${process.pid}`;
    if (legacy) {
      if (process.env.FAKE_HOST_NO_IDENTITY !== "1")
        record.identity = execFileSync("ps", ["-o", "lstart=", "-o", "comm=", "-p", String(process.pid)], { encoding: "utf8" }).trim();
    } else {
      Object.assign(record, {
        instance,
        version: process.env.FAKE_HOST_VERSION ?? "0.0.0",
      });
      if (process.env.FAKE_HOST_NO_OWNER !== "1") record.owner = process.env.GOAT2_HOST_OWNER ?? "app";
      if (appOwnerId !== "") {
        Object.assign(record, {
          ownerId: appOwnerId,
          startedAtMs: startedAt,
          dataDir,
          // As goat2-host: its group leader's start time + executable.
          identity:
            process.env.FAKE_HOST_IDENTITY ??
            // As goat2-host's process_identity: fixed locale and time zone, whatever this host's own.
            execFileSync("ps", ["-o", "lstart=", "-o", "comm=", "-p", String(process.pid)], {
              encoding: "utf8",
              env: { ...process.env, LC_ALL: "C", TZ: "UTC" },
            }).trim(),
        });
        if (process.env.FAKE_HOST_OWNER_LOG !== "skip") {
          appendFileSync(
            join(dataDir, "server-owner.log"),
            JSON.stringify({ generation, owner: `app:${appOwnerId}`, instance, pid: process.pid, started_at_ms: startedAt }) + "\n",
          );
        }
      }
    }
    writeFileSync(hostJson, JSON.stringify(record), { mode: 0o600 });
  }
  announced = true;
  const announce = () => console.log(JSON.stringify({ wsUrl: `ws://127.0.0.1:${port}/ws`, mcpUrl: null, port, generation }));
  if (!modes.has("no-announce")) setTimeout(announce, Number(process.env.FAKE_HOST_ANNOUNCE_DELAY_MS ?? 0));
  const exitCode = modes.has("crash-on-request") ? 1 : modes.has("exit-clean-on-request") ? 0 : null;
  if (exitCode !== null) {
    if (!process.env.FAKE_HOST_EXIT_DIR) throw new Error("crash-on-request and exit-clean-on-request need FAKE_HOST_EXIT_DIR");
    const request = join(process.env.FAKE_HOST_EXIT_DIR, String(process.pid));
    setInterval(() => {
      if (existsSync(request)) process.exit(exitCode);
    }, 10);
  }
});
