import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  COLD_LAUNCH_SHELL_WAIT_MS,
  DesktopShellEnvironment,
  discoverWithRetries,
  installPosixEnvironment,
  LIVE_ANSWER_WAIT_MS,
  LiveShellProbes,
  runCommandOutput,
  type CommandRunner,
} from "./DesktopShellEnvironment.ts";
import { buildEnvironmentCaptureCommand, extractEnvironmentValues } from "./shellEnvironmentCapture.ts";

const HOME = "/Users/me";
const WELL_KNOWN = ":/Users/me/.local/bin:/Users/me/.bun/bin:/Users/me/.npm-global/bin:/Users/me/.volta/bin:/Users/me/.cargo/bin:/Users/me/.nodenv/shims:/Users/me/.asdf/shims:/Users/me/.local/share/mise/shims:/Users/me/.nvm/current/bin:/Users/me/Library/pnpm:/Users/me/Library/Application Support/fnm/aliases/default/bin:/opt/homebrew/bin:/usr/local/bin";

/** A login shell that answers with the given variables (marker output as the real capture prints it). */
function answering(values: Record<string, string>, calls: string[] = []): CommandRunner {
  return async (command) => {
    calls.push(command);
    if (command === "/bin/launchctl") return "";
    let out = "";
    for (const [name, value] of Object.entries(values)) out += `__GOAT_ENV_${name}_START__\n${value}\n__GOAT_ENV_${name}_END__\n`;
    return out;
  };
}

const options = (run: CommandRunner, cacheFile = join(mkdtempSync(join(tmpdir(), "goat2-shellenv-")), "cache.json")) => ({
  platform: "darwin" as const,
  homeDirectory: HOME,
  cacheFile,
  run,
  userShell: "/bin/zsh",
});

describe("installPosixEnvironment (v1 rules)", () => {
  it("puts the login shell PATH first, then the inherited one, without repeats", async () => {
    const env: NodeJS.ProcessEnv = { PATH: "/usr/bin:/bin", SHELL: "/bin/zsh" };
    const answered = await installPosixEnvironment(env, options(answering({ PATH: "/opt/homebrew/bin:/Users/me/.local/bin:/usr/bin" })));
    assert.equal(answered, true);
    assert.equal(env.PATH, "/opt/homebrew/bin:/Users/me/.local/bin:/usr/bin:/bin");
  });

  it("falls back to launchctl's PATH when no shell answers, and the answer does not count as the person's", async () => {
    const calls: string[] = [];
    const run: CommandRunner = async (command) => {
      calls.push(command);
      return command === "/bin/launchctl" ? "/launchd/bin:/usr/bin\n" : "";
    };
    const env: NodeJS.ProcessEnv = { PATH: "/usr/bin:/bin", SHELL: "/bin/zsh" };
    assert.equal(await installPosixEnvironment(env, options(run)), false);
    assert.equal(env.PATH, "/launchd/bin:/usr/bin:/bin");
    assert.deepEqual(calls, ["/bin/zsh", "/bin/launchctl"], "the fallback shell is the same zsh, tried once");
  });

  it("does not start the next candidate shell while an earlier probe has not exited", async () => {
    const calls: string[] = [];
    const probes = new LiveShellProbes();
    const run: CommandRunner = async (command, _args, opts) => {
      calls.push(command);
      if (command === "/bin/launchctl") return "/launchd/bin\n";
      // A timed-out probe whose exit is never seen (stuck after SIGKILL).
      opts.probes?.track({ once: () => undefined });
      return "";
    };
    const env: NodeJS.ProcessEnv = { PATH: "/usr/bin", SHELL: "/bin/bash" };
    assert.equal(await installPosixEnvironment(env, { ...options(run), probes }), false);
    assert.deepEqual(calls, ["/bin/bash", "/bin/launchctl"], "a second login shell ran beside a live one");
    assert.equal(env.PATH, "/launchd/bin:/usr/bin");
  });


  it("keeps inherited values, prefers the shell's for preferred names, and hydrates locale together", async () => {
    const env: NodeJS.ProcessEnv = { PATH: "/usr/bin", SHELL: "/bin/zsh", SSH_AUTH_SOCK: "/inherited.sock", JAVA_HOME: "/inherited/java" };
    await installPosixEnvironment(
      env,
      options(answering({ PATH: "/usr/bin", SSH_AUTH_SOCK: "/shell.sock", JAVA_HOME: "/shell/java", PNPM_HOME: "/shell/pnpm", __MISE_DIFF: "d", LANG: "ko_KR.UTF-8" })),
    );
    assert.equal(env.SSH_AUTH_SOCK, "/inherited.sock");
    assert.equal(env.JAVA_HOME, "/inherited/java");
    assert.equal(env.PNPM_HOME, "/shell/pnpm");
    assert.equal(env.__MISE_DIFF, "d");
    assert.equal(env.LANG, "ko_KR.UTF-8");
  });

  it("sets UTF-8 LC_CTYPE when neither launchd nor the shell gives a locale", async () => {
    const env: NodeJS.ProcessEnv = { PATH: "/usr/bin", SHELL: "/bin/zsh" };
    await installPosixEnvironment(env, options(answering({ PATH: "/usr/bin" })));
    assert.equal(env.LC_CTYPE, "en_US.UTF-8");
  });
});

describe("DesktopShellEnvironment", () => {
  it("fills the host env, caches a good answer, and a later launch starts from the cache", async () => {
    const inherited = { PATH: "/usr/bin:/bin", SHELL: "/bin/zsh", HOME };
    const opts = options(answering({ PATH: "/shell/bin:/usr/bin" }));
    const target: NodeJS.ProcessEnv = { ...inherited, GOAT2_HOST_TOKEN: "t" };
    const first = new DesktopShellEnvironment(inherited, opts);
    assert.equal(first.installCached(target), false);
    assert.equal(target.PATH, "/usr/bin:/bin" + WELL_KNOWN, "no cache: inherited PATH + well-known folders");
    assert.equal(await first.refresh(target), true);
    assert.equal(target.PATH, "/shell/bin:/usr/bin:/bin" + WELL_KNOWN);
    assert.equal(target.GOAT2_HOST_TOKEN, "t", "non-shell names untouched");
    assert.equal(existsSync(opts.cacheFile), true);

    const next: NodeJS.ProcessEnv = { ...inherited };
    const second = new DesktopShellEnvironment(inherited, { ...opts, run: answering({}) });
    assert.equal(second.installCached(next), true);
    assert.equal(next.PATH, "/shell/bin:/usr/bin:/bin" + WELL_KNOWN);
  });

  it("ignores a cache made for another shell, and does not cache an answer from no shell", async () => {
    const opts = options(answering({ PATH: "/shell/bin" }));
    await new DesktopShellEnvironment({ PATH: "/usr/bin", SHELL: "/bin/zsh" }, opts).refresh({});
    const other = new DesktopShellEnvironment({ PATH: "/usr/bin", SHELL: "/bin/bash" }, opts);
    assert.equal(other.installCached({}), false);

    const silent = options(async () => "");
    const before = existsSync(silent.cacheFile);
    await new DesktopShellEnvironment({ PATH: "/usr/bin", SHELL: "/bin/zsh" }, silent).refresh({});
    assert.equal(existsSync(silent.cacheFile), before);
  });

  it("a refresh drops values the shell no longer sets", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh" };
    const target: NodeJS.ProcessEnv = { ...inherited };
    await new DesktopShellEnvironment(inherited, options(answering({ PATH: "/usr/bin", PNPM_HOME: "/p" }))).refresh(target);
    assert.equal(target.PNPM_HOME, "/p");
    await new DesktopShellEnvironment(inherited, options(answering({ PATH: "/usr/bin" }))).refresh(target);
    assert.equal(target.PNPM_HOME, undefined);
  });

  it("caches only v1's allowlist: session values (SSH_AUTH_SOCK, locale) are never restored", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh" };
    const opts = options(answering({ PATH: "/shell/bin", SSH_AUTH_SOCK: "/old-session.sock", LANG: "ko_KR.UTF-8", JAVA_HOME: "/shell/java" }));
    await new DesktopShellEnvironment(inherited, opts).refresh({});
    const cached = JSON.parse(readFileSync(opts.cacheFile, "utf8")) as { environment: Record<string, string> };
    assert.deepEqual(Object.keys(cached.environment).sort(), ["JAVA_HOME", "PATH"]);

    // Next launch: the session's own values win; only PATH (and __MISE_DIFF) are laid over them.
    const nextInherited = { PATH: "/usr/bin:/session/bin", SHELL: "/bin/zsh", JAVA_HOME: "/session/java", SSH_AUTH_SOCK: "/new-session.sock" };
    const target: NodeJS.ProcessEnv = { ...nextInherited };
    assert.equal(new DesktopShellEnvironment(nextInherited, { ...opts, run: answering({}) }).installCached(target), true);
    assert.equal(target.SSH_AUTH_SOCK, "/new-session.sock");
    assert.equal(target.JAVA_HOME, "/session/java");
    assert.equal(target.PATH, "/shell/bin:/usr/bin:/session/bin" + WELL_KNOWN, "cached PATH first, then the inherited one");
  });

  it("a refresh whose login shell does not answer keeps the cached answer", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh" };
    const opts = options(answering({ PATH: "/shell/bin:/usr/bin" }));
    await new DesktopShellEnvironment(inherited, opts).refresh({});
    const target: NodeJS.ProcessEnv = { ...inherited };
    const later = new DesktopShellEnvironment(inherited, { ...opts, run: async () => "" });
    assert.equal(later.installCached(target), true);
    assert.equal(await later.refresh(target), false);
    assert.equal(target.PATH, "/shell/bin:/usr/bin" + WELL_KNOWN);
  });

  it("a malformed or oversized cache is a miss, never an exception", () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh" };
    const dir = mkdtempSync(join(tmpdir(), "goat2-badcache-"));
    const cacheFile = join(dir, "cache.json");
    const key = JSON.stringify(["darwin", HOME, "/bin/zsh", ""]);
    for (const text of [
      "null",
      "[]",
      "{",
      JSON.stringify({ version: 1, key, environment: null }),
      JSON.stringify({ version: 1, key, environment: [] }),
      JSON.stringify({ version: 1, key, environment: { PATH: 7 } }),
      JSON.stringify({ version: 1, key, environment: {} }),
      JSON.stringify({ version: 1, key, environment: { PATH: "" } }),
      JSON.stringify({ version: 1, key, environment: { PATH: "  ", JAVA_HOME: "/j" } }),
      JSON.stringify({ version: 2, key, environment: { PATH: "/x" } }),
      JSON.stringify({ version: 1, key, environment: { PATH: "/x".padEnd(1024 * 1024 + 10, "x") } }),
    ]) {
      writeFileSync(cacheFile, text);
      const target: NodeJS.ProcessEnv = { ...inherited };
      assert.equal(new DesktopShellEnvironment(inherited, { ...options(answering({})), cacheFile }).installCached(target), false, text.slice(0, 40));
      assert.equal(target.PATH, "/usr/bin" + WELL_KNOWN);
    }
  });
});

describe("login shell probe, for real", () => {
  it("counts a probe as live until its exit is seen, killed ones included", async () => {
    const probes = new LiveShellProbes();
    const pending = runCommandOutput("/bin/sh", ["-c", "sleep 5"], { env: { PATH: "/usr/bin:/bin" }, timeoutMs: 300, probes });
    assert.equal(probes.allGone, false);
    assert.equal(await pending, "");
    for (let i = 0; i < 40 && !probes.allGone; i++) await new Promise((resolve) => setTimeout(resolve, 50));
    assert.equal(probes.allGone, true);
  });

  for (const shell of ["/bin/zsh", "/bin/bash"]) {
    // Linux machines often have no zsh (lane P5-N on lidge): only a missing zsh on Linux skips; anywhere else a missing
    // shell still fails the probe.
    it(`${shell} -ilc answers with its PATH through the v1 capture command`, { skip: process.platform === "linux" && shell === "/bin/zsh" && !existsSync(shell) ? "zsh is not installed on this Linux machine" : false }, async () => {
      const out = await runCommandOutput(shell, ["-ilc", buildEnvironmentCaptureCommand(shell, ["PATH", "HOME"])], {
        env: { PATH: "/usr/bin:/bin", HOME: process.env.HOME ?? "/" },
        timeoutMs: 15_000,
      });
      const values = extractEnvironmentValues(out, ["PATH", "HOME"]);
      // The person's own profile decides what PATH holds (mac-studio's ~/.bash_profile sets one without /usr/bin),
      // so check only that the capture returned an absolute PATH, not what is on it.
      assert.ok(values.PATH && values.PATH.split(":").some((entry) => entry.startsWith("/")), `no PATH from ${shell}`);
      assert.equal(values.HOME, process.env.HOME);
    });
    it(`${shell} -ilc captures a lowercase name (http_proxy & co., #5613)`, { skip: process.platform === "linux" && shell === "/bin/zsh" && !existsSync(shell) ? "zsh is not installed on this Linux machine" : false }, async () => {
      const out = await runCommandOutput(shell, ["-ilc", buildEnvironmentCaptureCommand(shell, ["goat2_probe_lowercase_5613"])], {
        env: { PATH: "/usr/bin:/bin", HOME: process.env.HOME ?? "/", goat2_probe_lowercase_5613: "http://proxy.corp:8080" },
        timeoutMs: 15_000,
      });
      assert.equal(extractEnvironmentValues(out, ["goat2_probe_lowercase_5613"]).goat2_probe_lowercase_5613, "http://proxy.corp:8080");
    });
  }

  it("a login shell that hangs is killed with its children at the deadline", async (t) => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-hangshell-"));
    const shell = join(dir, "hang-shell");
    const pidFile = join(dir, "child.pid");
    writeFileSync(shell, `#!/bin/sh\nsleep 30 &\necho $! > ${pidFile}\nwait\n`);
    chmodSync(shell, 0o755);
    const nativeTimeout = globalThis.setTimeout;
    let arm: (() => NodeJS.Timeout) | undefined;
    // Intercept only registration of the probe timer. Once the child is ready, its original
    // callback runs on a real 500 ms timer; the 10 s guard still kills a child that never starts.
    const registration = t.mock.method(globalThis, "setTimeout", ((callback: () => void, delay?: number) => {
      assert.equal(delay, 500);
      arm = () => nativeTimeout(callback, delay);
      return nativeTimeout(callback, 10_000);
    }) as typeof setTimeout);
    const pending = runCommandOutput(shell, ["-ilc", "true"], { env: { PATH: "/usr/bin:/bin" }, timeoutMs: 500 });
    registration.mock.restore();
    let settled = false;
    void pending.then(() => { settled = true; });
    const readyBy = Date.now() + 10_000;
    let timer: NodeJS.Timeout | undefined;
    try {
      while (!existsSync(pidFile) || !readFileSync(pidFile, "utf8").endsWith("\n")) {
        assert.ok(Date.now() < readyBy, "shell did not write its child pid");
        await new Promise((resolve) => nativeTimeout(resolve, 20));
      }
      assert.ok(arm, "probe timer was registered");
      assert.equal(settled, false, "the probe is still running when its deadline starts");
      const started = Date.now();
      timer = arm();
      const out = await pending;
      assert.equal(out, "");
      assert.ok(Date.now() - started < 3_000);
    } finally {
      if (timer) clearTimeout(timer);
    }
    const child = Number(readFileSync(pidFile, "utf8"));
    assert.ok(Number.isSafeInteger(child) && child > 0, "the shell wrote a valid child pid");
    // A killed process can linger as a zombie until launchd reaps it; poll instead of one fixed wait.
    const gone = () => {
      try {
        process.kill(child, 0);
        return false;
      } catch {
        return true;
      }
    };
    for (let i = 0; i < 40 && !gone(); i++) await new Promise((resolve) => setTimeout(resolve, 50));
    assert.ok(gone(), "the shell's child outlived the probe");
  });

  it("stop() (app quit) kills a hung login shell and its children, and no further probe starts", async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-quitshell-"));
    const shell = join(dir, "hang-shell");
    const pidFile = join(dir, "child.pid");
    const runs = join(dir, "runs");
    writeFileSync(shell, `#!/bin/sh\necho run >> ${runs}\nsleep 30 &\necho $! > ${pidFile}\nwait\n`);
    chmodSync(shell, 0o755);
    const environment = new DesktopShellEnvironment(
      { PATH: "/usr/bin:/bin", SHELL: shell },
      { platform: "darwin", homeDirectory: HOME, cacheFile: join(dir, "cache.json"), userShell: shell, loginShellTimeoutMs: 60_000 },
    );
    const target: NodeJS.ProcessEnv = {};
    const discovery = environment.startDiscovery(target, { delays: [0, 0, 0], sleep: async () => {} });
    for (let i = 0; i < 100 && !existsSync(pidFile); i++) await new Promise((resolve) => setTimeout(resolve, 20));
    const child = Number(readFileSync(pidFile, "utf8"));
    const started = Date.now();
    await environment.stop();
    assert.ok(Date.now() - started < 3_000, "stop() waited out the probe deadline");
    const gone = () => {
      try {
        process.kill(child, 0);
        return false;
      } catch {
        return true;
      }
    };
    for (let i = 0; i < 40 && !gone(); i++) await new Promise((resolve) => setTimeout(resolve, 50));
    assert.ok(gone(), "the hung shell's child outlived app quit");
    assert.equal(await discovery.first, false);
    assert.equal(await discovery.settled, false);
    assert.equal(readFileSync(runs, "utf8").trim().split("\n").length, 1, "a probe started after stop()");
  });

  it("stop() also kills a probe's child that outlived its shell and still holds stdout", async () => {
    const dir = mkdtempSync(join(tmpdir(), "goat2-orphanshell-"));
    const shell = join(dir, "orphan-shell");
    const pidFile = join(dir, "child.pid");
    // The shell exits at once; its background child keeps the stdout pipe open.
    writeFileSync(shell, `#!/bin/sh\nsleep 30 &\necho $! > ${pidFile}\nexit 0\n`);
    chmodSync(shell, 0o755);
    const environment = new DesktopShellEnvironment(
      { PATH: "/usr/bin:/bin", SHELL: shell },
      { platform: "darwin", homeDirectory: HOME, cacheFile: join(dir, "cache.json"), userShell: shell, loginShellTimeoutMs: 60_000 },
    );
    const discovery = environment.startDiscovery({}, { delays: [0, 0, 0], sleep: async () => {} });
    for (let i = 0; i < 100 && !existsSync(pidFile); i++) await new Promise((resolve) => setTimeout(resolve, 20));
    const child = Number(readFileSync(pidFile, "utf8"));
    // Let the shell itself exit first.
    await new Promise((resolve) => setTimeout(resolve, 300));
    const gone = () => {
      try {
        process.kill(child, 0);
        return false;
      } catch {
        return true;
      }
    };
    assert.equal(gone(), false, "fixture: the child should still be running");
    await environment.stop();
    for (let i = 0; i < 40 && !gone(); i++) await new Promise((resolve) => setTimeout(resolve, 50));
    const leaked = !gone();
    if (leaked) process.kill(child, "SIGKILL");
    assert.equal(leaked, false, "the probe's child outlived app quit");
    assert.equal(await discovery.first, false);
  });


});

describe("retries (v1 discoverWithRetries)", () => {
  it("retries with v1's growing gaps until an answer, POSIX only", async () => {
    const slept: number[] = [];
    const results = [false, false, true];
    const answered = await discoverWithRetries(async () => results.shift() ?? false, "darwin", () => true, {
      sleep: async (ms) => void slept.push(ms),
    });
    assert.equal(answered, true);
    assert.deepEqual(slept, [30_000, 120_000]);

    let calls = 0;
    assert.equal(await discoverWithRetries(async () => (calls++, false), "win32", () => true, { sleep: async () => {} }), false);
    assert.equal(calls, 1);
  });

  it("stops when an earlier probe is not known to have exited, and after the last gap", async () => {
    let calls = 0;
    assert.equal(await discoverWithRetries(async () => (calls++, false), "darwin", () => false, { sleep: async () => {} }), false);
    assert.equal(calls, 1);
    calls = 0;
    assert.equal(await discoverWithRetries(async () => (calls++, false), "darwin", () => true, { sleep: async () => {} }), false);
    assert.equal(calls, 4, "one discovery + three retries");
  });

  it("startDiscovery settles first with the first answer; a later answer updates the host env and is reported", async () => {
    let call = 0;
    const run: CommandRunner = async (command) => {
      if (command === "/bin/launchctl") return "";
      call += 1;
      return call >= 2 ? "__GOAT_ENV_PATH_START__\n/late/bin:/usr/bin\n__GOAT_ENV_PATH_END__\n" : "";
    };
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh" };
    const target: NodeJS.ProcessEnv = { ...inherited };
    const environment = new DesktopShellEnvironment(inherited, options(run));
    let late = 0;
    const discovery = environment.startDiscovery(target, { onLateAnswer: () => void late++, sleep: async () => {} });
    assert.equal(await discovery.first, false);
    assert.equal(await discovery.settled, true);
    assert.equal(late, 1);
    assert.equal(target.PATH, "/late/bin:/usr/bin" + WELL_KNOWN);
  });
});

const SSH_SESSION = {
  SSH_CLIENT: "203.0.113.7 50000 22",
  SSH_CONNECTION: "203.0.113.7 50000 192.0.2.1 22",
  SSH_TTY: "/dev/ttys009",
} as const;
const sshNames = (env: NodeJS.ProcessEnv) => Object.keys(env).filter((name) => name in SSH_SESSION).sort();

describe("an app opened over SSH on macOS (corpus macos-open-over-ssh-inherits-ssh-environment, #3710)", () => {
  it("the login shell probe, the host env and the cached launch carry no SSH session variables", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh", HOME, SSH_AUTH_SOCK: "/agent.sock", ...SSH_SESSION };
    const probeEnvs: NodeJS.ProcessEnv[] = [];
    const run: CommandRunner = async (command, args, opts) => {
      probeEnvs.push(opts.env);
      return answering({ PATH: "/shell/bin" })(command, args, opts);
    };
    const opts = options(run);
    const environment = new DesktopShellEnvironment(inherited, opts);
    const target: NodeJS.ProcessEnv = { ...inherited, GOAT2_DATA_DIR: "/data" };
    environment.installCached(target);
    assert.deepEqual(sshNames(target), [], "the host env kept the SSH session");
    assert.equal(await environment.refresh(target), true);
    assert.deepEqual(sshNames(target), []);
    assert.ok(probeEnvs.length > 0);
    for (const env of probeEnvs) assert.deepEqual(sshNames(env), [], "the login shell ran as an SSH session");
    assert.equal(target.SSH_AUTH_SOCK, "/agent.sock", "the agent socket is kept");
    assert.equal(target.GOAT2_DATA_DIR, "/data");

    const next: NodeJS.ProcessEnv = { ...inherited };
    assert.equal(new DesktopShellEnvironment(inherited, opts).installCached(next), true);
    assert.deepEqual(sshNames(next), []);
  });

  it("on Linux the SSH variables stay: an app started over SSH there may really be shown remotely", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/bash", HOME, ...SSH_SESSION };
    const target: NodeJS.ProcessEnv = { ...inherited };
    const environment = new DesktopShellEnvironment(inherited, { ...options(answering({ PATH: "/shell/bin" })), platform: "linux" });
    environment.installCached(target);
    await environment.refresh(target);
    assert.deepEqual(sshNames(target), ["SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"]);
  });
});

const pathKeys = (env: NodeJS.ProcessEnv) => Object.keys(env).filter((name) => name.toUpperCase() === "PATH");
const WINDOWS_SHELL = "C:/Program Files/Git/bin/bash.exe";

describe("Windows spells it Path (corpus env-path-vs-PATH-casing)", () => {
  it("installPosixEnvironment merges into the inherited Path instead of adding a second PATH", async () => {
    const env: NodeJS.ProcessEnv = { Path: "C:\\Windows\\system32", SHELL: WINDOWS_SHELL };
    const answered = await installPosixEnvironment(env, { ...options(answering({ PATH: "C:\\shims" })), platform: "win32" });
    assert.equal(answered, true);
    assert.deepEqual(pathKeys(env), ["Path"], "a second PATH key sits next to Path");
    assert.equal(env.Path, "C:\\shims;C:\\Windows\\system32");
  });

  it("the host env, the cache and a cached launch keep exactly one Path with the merged value", async () => {
    const inherited = { Path: "C:\\Windows\\system32", SHELL: WINDOWS_SHELL };
    const opts = { ...options(answering({ PATH: "C:\\shims" })), platform: "win32" as const };
    const target: NodeJS.ProcessEnv = { ...inherited, GOAT2_DATA_DIR: "C:\\data" };
    const environment = new DesktopShellEnvironment(inherited, opts);
    environment.installCached(target);
    assert.deepEqual(pathKeys(target), ["Path"]);
    assert.equal(target.Path, "C:\\Windows\\system32", "no answer yet: the inherited Path is kept");
    assert.equal(await environment.refresh(target), true);
    assert.deepEqual(pathKeys(target), ["Path"], "a second PATH key sits next to Path");
    assert.equal(target.Path, "C:\\shims;C:\\Windows\\system32");

    const next: NodeJS.ProcessEnv = { ...inherited };
    assert.equal(new DesktopShellEnvironment(inherited, { ...opts, run: answering({}) }).installCached(next), true);
    assert.deepEqual(pathKeys(next), ["Path"]);
    assert.equal(next.Path, "C:\\shims;C:\\Windows\\system32");
  });

  it("strips ephemeral fnm_multishells entries from cached PATH across launches", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh", HOME };
    const opts = options(
      answering({ PATH: "/var/folders/xx/T/fnm_multishells/12345_170000/bin:/opt/homebrew/bin:/usr/bin" }),
    );
    const target: NodeJS.ProcessEnv = { ...inherited };
    const env1 = new DesktopShellEnvironment(inherited, opts);
    assert.equal(await env1.refresh(target), true);
    const next: NodeJS.ProcessEnv = { ...inherited };
    assert.equal(new DesktopShellEnvironment(inherited, { ...opts, run: answering({}) }).installCached(next), true);
    assert.ok(next.PATH?.includes("/opt/homebrew/bin"));
    assert.equal(next.PATH?.includes("fnm_multishells"), false);
  });
});

// #5591 / #5613: a Finder launch has launchd's minimal environment, so the Claude credential and the corporate
// proxy the person exports in ~/.zshrc must come from the login shell, and must never be written to disk.
const KEY = "sk-ant-canary-5591";
const PROXY = "http://user:canary-pw-5613@proxy.corp:8080";
const EXPORTS: Record<string, string> = {
  ANTHROPIC_API_KEY: KEY,
  ANTHROPIC_BASE_URL: "https://gateway.corp.example",
  HTTP_PROXY: PROXY,
  HTTPS_PROXY: PROXY,
  ALL_PROXY: PROXY,
  NO_PROXY: "localhost,.corp",
  https_proxy: PROXY,
  no_proxy: "localhost,.corp",
  CODEX_CA_CERTIFICATE: "/etc/corp-ca.pem",
  REQUESTS_CA_BUNDLE: "/etc/corp-ca.pem",
  NODE_EXTRA_CA_CERTS: "/etc/corp-ca.pem",
};

describe("a Finder launch gets the login shell's credentials and proxies (#5591, #5613)", () => {
  it("asks the login shell for them and puts them in the host env", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh", HOME };
    const captures: string[] = [];
    const run: CommandRunner = async (command, args, opts) => {
      if (command !== "/bin/launchctl") captures.push(args[1] ?? "");
      return answering({ PATH: "/shell/bin", ...EXPORTS })(command, args, opts);
    };
    const target: NodeJS.ProcessEnv = { ...inherited };
    const environment = new DesktopShellEnvironment(inherited, options(run));
    environment.installCached(target);
    assert.equal(await environment.refresh(target), true);
    for (const [name, value] of Object.entries(EXPORTS)) assert.equal(target[name], value, name);
    for (const name of ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN", "https_proxy", "no_proxy", "CODEX_CA_CERTIFICATE"]) {
      assert.ok(captures[0]?.includes(`printenv ${name}`), `the capture does not ask for ${name}`);
    }
  });

  it("a value the launch environment sets wins for its whole group", async () => {
    const inherited = {
      PATH: "/usr/bin",
      SHELL: "/bin/zsh",
      HOME,
      ANTHROPIC_AUTH_TOKEN: "launchd-token",
      HTTPS_PROXY: "http://launchd-proxy:3128",
      CODEX_CA_CERTIFICATE: "/launchd/ca.pem",
    };
    const target: NodeJS.ProcessEnv = { ...inherited };
    await new DesktopShellEnvironment(inherited, options(answering({ PATH: "/shell/bin", ...EXPORTS }))).refresh(target);
    assert.equal(target.ANTHROPIC_AUTH_TOKEN, "launchd-token");
    assert.equal(target.ANTHROPIC_API_KEY, undefined, "a shell key was mixed with the launch environment's token");
    assert.equal(target.ANTHROPIC_BASE_URL, undefined);
    assert.equal(target.HTTPS_PROXY, "http://launchd-proxy:3128");
    for (const name of ["HTTP_PROXY", "ALL_PROXY", "NO_PROXY", "https_proxy", "no_proxy"]) assert.equal(target[name], undefined, name);
    assert.equal(target.CODEX_CA_CERTIFICATE, "/launchd/ca.pem");
    assert.equal(target.REQUESTS_CA_BUNDLE, "/etc/corp-ca.pem", "a CA path the launch lacks still fills in");
  });

  it("never writes a credential or a proxy URL to the cache or the log; the cache keeps their names", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh", HOME };
    const lines: string[] = [];
    const opts = { ...options(answering({ PATH: "/shell/bin", ...EXPORTS })), log: (line: string) => lines.push(line) };
    const environment = new DesktopShellEnvironment(inherited, opts);
    environment.installCached({});
    await environment.refresh({});
    const text = readFileSync(opts.cacheFile, "utf8");
    assert.equal(text.includes(KEY), false, "the API key is in the cache");
    assert.equal(text.includes("canary-pw-5613"), false, "the proxy password is in the cache");
    assert.equal(text.includes("gateway.corp.example"), false);
    const cached = JSON.parse(text) as { environment: Record<string, string>; shellOnly: string[] };
    assert.deepEqual(
      [...cached.shellOnly].sort(),
      ["ALL_PROXY", "ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "https_proxy", "no_proxy"].sort(),
    );
    assert.equal(cached.environment.CODEX_CA_CERTIFICATE, "/etc/corp-ca.pem", "CA paths are cached like SSL_CERT_FILE");
    for (const line of lines) assert.equal(line.includes(KEY) || line.includes("canary-pw-5613"), false, line);

    const next: NodeJS.ProcessEnv = { ...inherited };
    const later = new DesktopShellEnvironment(inherited, { ...opts, run: answering({}) });
    assert.equal(later.installCached(next), true);
    assert.equal(next.ANTHROPIC_API_KEY, undefined, "a cached launch read the key back from disk");
    assert.equal(next.HTTPS_PROXY, undefined);
    assert.equal(later.needsLiveAnswer, true, "the next launch must wait for the shell's key");
  });

  it("a cached launch waits for the live answer only when it lacks what the shell exported", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh", HOME };
    const withKey = options(answering({ PATH: "/shell/bin", ANTHROPIC_API_KEY: KEY }));
    await new DesktopShellEnvironment(inherited, withKey).refresh({});
    const fromCache = (launch: NodeJS.ProcessEnv, cacheFile: string) => {
      const environment = new DesktopShellEnvironment(launch, { ...options(answering({})), cacheFile });
      assert.equal(environment.installCached({ ...launch }), true);
      return environment.needsLiveAnswer;
    };
    assert.equal(fromCache(inherited, withKey.cacheFile), true);
    assert.equal(fromCache({ ...inherited, ANTHROPIC_API_KEY: "terminal-key" }, withKey.cacheFile), false, "the launch has its own key");

    const plain = options(answering({ PATH: "/shell/bin" }));
    await new DesktopShellEnvironment(inherited, plain).refresh({});
    assert.equal(fromCache(inherited, plain.cacheFile), false);

    // A cache written before shellOnly existed cannot say, so that one launch waits.
    const key = JSON.stringify(["darwin", HOME, "/bin/zsh", ""]);
    writeFileSync(plain.cacheFile, JSON.stringify({ version: 1, key, environment: { PATH: "/shell/bin" } }));
    assert.equal(fromCache(inherited, plain.cacheFile), true);
    for (const bad of [{ shellOnly: "ANTHROPIC_API_KEY" }, { shellOnly: [7] }]) {
      writeFileSync(plain.cacheFile, JSON.stringify({ version: 1, key, environment: { PATH: "/shell/bin" }, ...bad }));
      const environment = new DesktopShellEnvironment(inherited, { ...options(answering({})), cacheFile: plain.cacheFile });
      assert.equal(environment.installCached({}), false, "a malformed shellOnly is a cache miss");
    }
  });

  it("starts without login-shell stall on warm cache (while awaiting macOS session CA), bounds cold launches, and waits for owed credentials/proxies", async () => {
    const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh", HOME };
    const opts = options(answering({ PATH: "/shell/bin" }));
    await new DesktopShellEnvironment(inherited, opts).refresh({});

    // Warm cache without owed live-only settings: waits only for fast session CA recovery, NEVER for the login shell.
    let releaseCA!: (value: string) => void;
    const caPromise = new Promise<string>((resolve) => (releaseCA = resolve));
    const never = new Promise<boolean>(() => undefined);
    const cachedTarget: NodeJS.ProcessEnv = { ...inherited };
    const warmLaunch = new DesktopShellEnvironment(inherited, {
      ...opts,
      run: async (command) => (command === "/bin/launchctl" ? caPromise : never.then(() => "")),
    });
    assert.equal(warmLaunch.installCached(cachedTarget), true);
    assert.equal(warmLaunch.needsLiveAnswer, false);
    assert.equal(cachedTarget.LC_CTYPE, "en_US.UTF-8", "macOS fallback locale applied immediately");
    const warmDiscovery = warmLaunch.startDiscovery(cachedTarget, { delays: [] });
    const warmWaits: number[] = [];
    let warmResolved = false;
    const warmReady = warmLaunch.hostStartReady(warmDiscovery.first, true, async (ms) => {
      warmWaits.push(ms);
    }).then(() => {
      warmResolved = true;
    });
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(warmResolved, false, "warm macOS spawn must await fast launchSessionCA");
    releaseCA("/Library/Certificates/Corp.pem\n");
    await warmReady;
    assert.equal(warmResolved, true);
    assert.equal(cachedTarget.NODE_EXTRA_CA_CERTS, "/Library/Certificates/Corp.pem");
    assert.deepEqual(warmWaits, [], "cached launch without owed live-only env must not stall on login shell");

    // Uncached cold launch: bounded by COLD_LAUNCH_SHELL_WAIT_MS instead of 10 s.
    const coldTarget: NodeJS.ProcessEnv = { ...inherited };
    const coldLaunch = new DesktopShellEnvironment(inherited, options(answering({ PATH: "/shell/bin" })));
    assert.equal(coldLaunch.installCached(coldTarget), false);
    const coldWaits: number[] = [];
    await coldLaunch.hostStartReady(never, false, async (ms) => {
      coldWaits.push(ms);
    });
    assert.deepEqual(coldWaits, [COLD_LAUNCH_SHELL_WAIT_MS]);

    // Cache explicitly says the shell exported live-only credentials/proxies absent from launch env: waits up to LIVE_ANSWER_WAIT_MS.
    const owedOpts = options(answering({ PATH: "/shell/bin", HTTPS_PROXY: PROXY }));
    await new DesktopShellEnvironment(inherited, owedOpts).refresh({});
    const owedLaunch = new DesktopShellEnvironment(inherited, { ...options(answering({})), cacheFile: owedOpts.cacheFile });
    assert.equal(owedLaunch.installCached({ ...inherited }), true);
    assert.equal(owedLaunch.needsLiveAnswer, true);
    const owedWaits: number[] = [];
    await owedLaunch.hostStartReady(never, true, async (ms) => {
      owedWaits.push(ms);
    });
    assert.deepEqual(owedWaits, [LIVE_ANSWER_WAIT_MS]);
  });

  it("firstAnswer settles once the shell's proxy variables are in the target, and at once before discovery", async () => {
    const target: NodeJS.ProcessEnv = {};
    const environment = new DesktopShellEnvironment({ PATH: "/usr/bin:/bin" }, options(answering({ PATH: "/shell/bin", HTTPS_PROXY: PROXY })));
    await environment.firstAnswer();
    assert.equal(target.HTTPS_PROXY, undefined);
    environment.startDiscovery(target, { delays: [] });
    await environment.firstAnswer();
    assert.equal(target.HTTPS_PROXY, PROXY);
  });

  it("the capture takes lowercase names and still refuses anything that is not a shell identifier", () => {
    for (const shell of ["/bin/zsh", "/bin/bash", "/usr/bin/fish", "/opt/homebrew/bin/nu"]) {
      const command = buildEnvironmentCaptureCommand(shell, ["https_proxy", "__MISE_DIFF", "ANTHROPIC_API_KEY"]);
      assert.ok(command.includes("https_proxy"), shell);
      for (const bad of ["A;B", "A B", "a-b", "$(id)", "`id`", "1ABC", "A\n", "", "A'B", "A\"B", "http_proxy}"]) {
        assert.throws(() => buildEnvironmentCaptureCommand(shell, [bad]), /Unsupported environment variable name/, JSON.stringify([shell, bad]));
      }
    }
  });
});

describe("host CA discovery with the node options fuse disabled", () => {
  const inherited = { PATH: "/usr/bin", SHELL: "/bin/zsh" };
  const ca = "/Library/Certificates/Company Roots.pem";

  it("recovers only the launch session CA for the host even when the shell supplies PATH", async () => {
    const target: NodeJS.ProcessEnv = {};
    const run: CommandRunner = async (command, args, opts) => {
      if (command !== "/bin/launchctl") return answering({ PATH: "/shell/bin", NODE_OPTIONS: "--inspect" })(command, args, opts);
      assert.deepEqual(args, ["getenv", "NODE_EXTRA_CA_CERTS"]);
      assert.deepEqual(opts.env, {});
      return ca + "\n";
    };
    const opts = options(run);
    const environment = new DesktopShellEnvironment(inherited, opts);
    assert.equal(environment.installCached(target), false);
    assert.equal(await environment.refresh(target), true);
    assert.equal(target.NODE_EXTRA_CA_CERTS, ca);
    assert.equal(target.NODE_OPTIONS, undefined);
    assert.equal("NODE_EXTRA_CA_CERTS" in inherited, false);
    const next: NodeJS.ProcessEnv = {};
    assert.equal(new DesktopShellEnvironment(inherited, opts).installCached(next), true);
    assert.equal(next.NODE_EXTRA_CA_CERTS, undefined, "a session-specific trust setting survived into another launch");
  });

  it("restores the current launch session CA before a slow login shell can miss the cached start", async () => {
    const opts = options(answering({ PATH: "/shell/bin", NODE_EXTRA_CA_CERTS: "/old.pem" }));
    await new DesktopShellEnvironment(inherited, opts).refresh({});
    const target: NodeJS.ProcessEnv = {};
    const run: CommandRunner = async (command, args) => {
      if (command === "/bin/launchctl") return args[1] === "NODE_EXTRA_CA_CERTS" ? ca : "";
      assert.equal(target.NODE_EXTRA_CA_CERTS, ca);
      return "";
    };
    const environment = new DesktopShellEnvironment(inherited, { ...opts, run });
    assert.equal(environment.installCached(target), true);
    assert.equal(target.NODE_EXTRA_CA_CERTS, "/old.pem");
    assert.equal(await environment.refresh(target), false);
    assert.equal(target.NODE_EXTRA_CA_CERTS, ca);
    assert.ok(target.PATH?.startsWith("/shell/bin:"));
  });

  it("preserves an inherited CA and never probes launchd on other platforms", async () => {
    for (const platform of ["darwin", "linux"] as const) {
      const calls: string[] = [];
      const launch = platform === "darwin" ? { ...inherited, NODE_EXTRA_CA_CERTS: ca } : inherited;
      const opts = options(answering({ PATH: "/shell/bin", NODE_EXTRA_CA_CERTS: "/shell.pem" }, calls));
      const target: NodeJS.ProcessEnv = {};
      await new DesktopShellEnvironment(launch, { ...opts, platform }).refresh(target);
      assert.equal(target.NODE_EXTRA_CA_CERTS, platform === "darwin" ? ca : "/shell.pem");
      assert.deepEqual(calls, ["/bin/zsh"]);
    }
  });

  it("leaves shell discovery intact for absent or malformed launch session paths", async () => {
    for (const value of ["", "\n", "relative.pem", "/one\n/two\n", "/bad\0path"]) {
      const run: CommandRunner = async (command, args, opts) => command === "/bin/launchctl"
        ? value
        : answering({ PATH: "/shell/bin", NODE_EXTRA_CA_CERTS: "/shell.pem" })(command, args, opts);
      const target: NodeJS.ProcessEnv = {};
      await new DesktopShellEnvironment(inherited, options(run)).refresh(target);
      assert.equal(target.NODE_EXTRA_CA_CERTS, "/shell.pem");
    }
  });
});
