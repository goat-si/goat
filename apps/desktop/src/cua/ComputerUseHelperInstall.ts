// @effect-diagnostics nodeBuiltinImport:off -- This desktop-only module owns the installed helper's directories and links.
import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFSP from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeUtil from "node:util";

import { COMPUTER_USE_HELPER_NAME } from "@goat/shared/cuaDriverRelease";
import * as HostProcess from "@goat/shared/HostProcess";

import {
  classifyHelperBundle,
  helperBundle,
  openHelperSession,
  probeHelperGrants,
  spawnHelperProcess,
} from "./ComputerUseHelper.ts";
import { windowsHelperBundle } from "./ComputerUseHelperWindows.ts";

/**
 * The installed copy of "GOAT Computer Use.app" (ADR-0023, #1162). A Developer ID GOAT.app seeds
 * it from Contents/Helpers into the desktop state directory and runs it from one fixed path:
 *
 *   computer-use-helper/GOAT Computer Use.app       the build that runs
 *   computer-use-helper/generations/<cdhash>/       the build it replaced, kept for rollback
 *   computer-use-helper/previous, rejected          links into generations
 *   computer-use-helper/locks/<id>.lock             active peer session locks (JSON { pid, owner? })
 *
 * The path never changes because macOS keys its screen capture approvals to the executable's path
 * as well as its signature (#2175); a path per build asked for them again after every update. A
 * new build is staged in generations without extended attributes, must satisfy the running
 * GOAT.app's team and the helper's bundle id with an intact seal, and must answer hello. It moves
 * to the fixed path only while no helper runs and no active peer holds a lock, and the build it
 * replaces moves into generations.
 * A build that lost grants its predecessor had is moved back out and remembered in rejected, so
 * it is not copied again on every start. Ad-hoc and dev builds run the helper in place: an ad-hoc
 * signature has no team to check a copy against.
 */

export interface HelperCodeSignature {
  readonly cdhash: string;
  /** The Developer ID team, absent for ad-hoc code. */
  readonly team: string | undefined;
}

/** Directory under `<root>` holding per-peer `.lock` files for live helper sessions. */
export const HELPER_PEER_LOCKS_DIR = "locks";

interface HelperPeerLockHolder {
  readonly lockPath: string;
  readonly pid?: number;
  readonly owner?: string;
}

export interface HelperInstallDependencies {
  readonly signature: (bundle: string) => Promise<HelperCodeSignature | undefined>;
  /** Whether the bundle's seal is intact and it satisfies the requirement text. */
  readonly satisfies: (bundle: string, requirement: string) => Promise<boolean>;
  readonly copy: (from: string, to: string) => Promise<void>;
  /** Starts the bundle's helper and resolves once its hello names the expected bundle id. */
  readonly probe: (bundle: string, bundleId: string) => Promise<void>;
  /** Whether two helper bundles carry byte-identical Cua Driver executables. */
  readonly sameDriver: (bundle: string, other: string) => Promise<boolean>;
  readonly grants: (
    bundle: string,
    bundleId: string,
  ) => Promise<{ readonly accessibility: boolean; readonly screenRecording: boolean }>;
  /** Whether a peer lock's recorded PID is still alive. Defaults to signal-0 probing. */
  readonly isProcessAlive?: (pid: number) => boolean;
  /** Epoch ms of the most recent system boot; lock files older than this are pruned as stale. */
  readonly bootTimeMs?: () => number;
}

export interface HelperInstallInput {
  /** GOAT.app; its team anchors the requirement every installed build must meet. */
  readonly app: string;
  /** The helper GOAT.app carries, sealed inside it. */
  readonly source: string;
  readonly bundleId: string;
  /** `<stateDir>/computer-use-helper`. */
  readonly root: string;
  /** A helper is running; a switch waits until it has stopped. */
  readonly busy: boolean;
}

export type HelperInstallResult =
  | { readonly kind: "found"; readonly path: string; readonly note?: string }
  | { readonly kind: "unusable"; readonly message: string };

const HELPER_APP = COMPUTER_USE_HELPER_NAME + ".app";
/** A generation directory is named for its code directory hash: no separators, no dots. */
const GENERATION_NAME = /^[0-9A-Za-z]+$/u;
type Grants = { readonly accessibility: boolean; readonly screenRecording: boolean };
const lostGrant = (before: Grants, after: Grants | undefined) =>
  (before.accessibility && !after?.accessibility) ||
  (before.screenRecording && !after?.screenRecording);

const BOOT_TIME_SKEW_MS = 5_000;
// @effect-diagnostics-next-line globalDate:off -- Compares filesystem mtime against system boot time outside Effect.
const defaultBootTimeMs = (): number => Date.now() - NodeOS.uptime() * 1000;

const processAlive = (pid: number): boolean => {
  if (!Number.isSafeInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    // `<root>/locks` is 0o700 per-user; EPERM indicates a recycled PID owned by another user
    // (such as a root daemon after reboot), while ESRCH means the process no longer exists.
    return false;
  }
};

const parsePeerLock = (
  text: string,
): { readonly pid: number; readonly owner?: string } | undefined => {
  const trimmed = text.trim();
  if (/^[1-9]\d*$/u.test(trimmed)) {
    const pid = Number(trimmed);
    return Number.isSafeInteger(pid) && pid > 0 ? { pid } : undefined;
  }
  try {
    const parsed = JSON.parse(trimmed) as { readonly pid?: unknown; readonly owner?: unknown };
    if (
      typeof parsed !== "object" ||
      parsed === null ||
      typeof parsed.pid !== "number" ||
      !Number.isSafeInteger(parsed.pid) ||
      parsed.pid <= 0
    )
      return undefined;
    const owner =
      typeof parsed.owner === "string" && parsed.owner.trim().length > 0
        ? parsed.owner.trim()
        : undefined;
    return owner === undefined ? { pid: parsed.pid } : { pid: parsed.pid, owner };
  } catch {
    return undefined;
  }
};

/**
 * Checks `<root>/locks/*.lock` for an active peer holding the installed helper bundle.
 * Stale locks written before the current system boot or whose PID is no longer alive are
 * removed; unreadable or malformed recent lock files fail safe (treated as active) so a live
 * peer session is never disrupted.
 */
async function inspectHelperPeerLock(
  root: string,
  isProcessAlive: (pid: number) => boolean = processAlive,
  bootTimeMs: () => number = defaultBootTimeMs,
): Promise<HelperPeerLockHolder | undefined> {
  const locksDir = NodePath.join(root, HELPER_PEER_LOCKS_DIR);
  let entries: string[];
  try {
    entries = await NodeFSP.readdir(locksDir);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    return { lockPath: locksDir };
  }
  const bootCutoffMs = bootTimeMs() - BOOT_TIME_SKEW_MS;
  let active: HelperPeerLockHolder | undefined;
  for (const entry of entries.sort()) {
    if (entry.startsWith(".") || !entry.endsWith(".lock")) continue;
    const lockPath = NodePath.join(locksDir, entry);
    let mtimeMs: number;
    try {
      mtimeMs = (await NodeFSP.stat(lockPath)).mtimeMs;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") continue;
      active ??= { lockPath };
      continue;
    }
    if (mtimeMs < bootCutoffMs) {
      await NodeFSP.rm(lockPath, { force: true }).catch(() => undefined);
      continue;
    }
    let content: string;
    try {
      content = await NodeFSP.readFile(lockPath, "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") continue;
      active ??= { lockPath };
      continue;
    }
    const parsed = parsePeerLock(content);
    if (parsed === undefined) {
      active ??= { lockPath };
      continue;
    }
    if (isProcessAlive(parsed.pid)) {
      active ??= {
        lockPath,
        pid: parsed.pid,
        ...(parsed.owner === undefined ? {} : { owner: parsed.owner }),
      };
      continue;
    }
    await NodeFSP.rm(lockPath, { force: true }).catch(() => undefined);
  }
  return active;
}

/**
 * Acquires a peer session lock under `<root>/locks/` via atomic temp-file rename so other
 * processes defer bundle swaps while the peer holds a live helper session.
 */
export async function acquireHelperPeerLock(
  root: string,
  options: { readonly pid?: number; readonly owner?: string } = {},
): Promise<{ readonly path: string; readonly release: () => Promise<void> }> {
  const pid = options.pid ?? process.pid;
  const locksDir = NodePath.join(root, HELPER_PEER_LOCKS_DIR);
  await NodeFSP.mkdir(locksDir, { recursive: true, mode: 0o700 });
  const id = NodeCrypto.randomUUID();
  const tempPath = NodePath.join(locksDir, `.tmp-${id}`);
  const lockPath = NodePath.join(locksDir, `${pid}-${id}.lock`);
  const payload = JSON.stringify({
    pid,
    ...(options.owner === undefined ? {} : { owner: options.owner }),
  });
  try {
    await NodeFSP.writeFile(tempPath, payload, { mode: 0o600 });
    await NodeFSP.rename(tempPath, lockPath);
  } catch (error) {
    await NodeFSP.rm(tempPath, { force: true }).catch(() => undefined);
    throw error;
  }
  let released = false;
  return {
    path: lockPath,
    release: async () => {
      if (released) return;
      released = true;
      await NodeFSP.rm(lockPath, { force: true }).catch(() => undefined);
    },
  };
}

const deferredByPeerNote = (holder: HelperPeerLockHolder): string => {
  const details = [
    ...(holder.owner ? [holder.owner] : []),
    ...(holder.pid === undefined ? [] : [`pid ${holder.pid}`]),
  ];
  const who = details.length > 0 ? ` (${details.join(", ")})` : "";
  return (
    "Deferred updating " +
    COMPUTER_USE_HELPER_NAME +
    " because an active peer" +
    who +
    " holds its lock."
  );
};

export function makeHelperInstaller(dependencies: HelperInstallDependencies) {
  const install = async (input: HelperInstallInput): Promise<HelperInstallResult> => {
    const generations = NodePath.join(input.root, "generations");
    const active = NodePath.join(input.root, HELPER_APP);
    const bundleOf = (generation: string) => NodePath.join(generations, generation, HELPER_APP);
    /** The generation a link this installer wrote names; anything else reads as no link. */
    const linked = async (name: string) => {
      const target = await NodeFSP.readlink(NodePath.join(input.root, name)).catch(() => undefined);
      const generation = target === undefined ? undefined : NodePath.basename(target);
      if (
        generation === undefined ||
        !GENERATION_NAME.test(generation) ||
        target !== NodePath.join("generations", generation)
      )
        return undefined;
      return (await NodeFSP.stat(NodePath.join(generations, generation)).then(
        (stat) => stat.isDirectory(),
        () => false,
      ))
        ? generation
        : undefined;
    };
    const point = async (name: string, generation: string | undefined) => {
      const link = NodePath.join(input.root, name);
      if (generation === undefined) return NodeFSP.rm(link, { force: true });
      const fresh = NodePath.join(input.root, "." + name + "-" + NodeCrypto.randomUUID());
      await NodeFSP.symlink(NodePath.join("generations", generation), fresh);
      // rename(2) replaces the old link in one step, so a reader sees the old or the new one.
      await NodeFSP.rename(fresh, link).catch(async (error: NodeJS.ErrnoException) => {
        // Windows refuses to rename over a directory link and has no atomic swap.
        if (error.code !== "EPERM" || HostProcess.Platform.defaultValue() !== "win32") throw error;
        await NodeFSP.rm(link, { force: true });
        await NodeFSP.rename(fresh, link);
      });
    };
    /** Moves a bundle by renaming it, replacing whatever is left at the destination. */
    const move = async (from: string, to: string) => {
      await NodeFSP.rm(to, { recursive: true, force: true });
      await NodeFSP.mkdir(NodePath.dirname(to), { recursive: true });
      await NodeFSP.rename(from, to);
    };

    const team = (await dependencies.signature(input.app))?.team;
    if (team === undefined) return { kind: "found", path: input.source };
    const requirement =
      'anchor apple generic and certificate leaf[subject.OU] = "' +
      team +
      '" and identifier "' +
      input.bundleId +
      '"';
    const wanted = (await dependencies.signature(input.source))?.cdhash;
    if (
      wanted === undefined ||
      !GENERATION_NAME.test(wanted) ||
      !(await dependencies.satisfies(input.source, requirement))
    )
      return {
        kind: "unusable",
        message:
          COMPUTER_USE_HELPER_NAME +
          " in GOAT.app is not signed by GOAT's team as " +
          input.bundleId +
          ".",
      };

    // Checked on every use: the directory is writable by the user, so a name proves nothing.
    const valid = async (generation: string | undefined) =>
      generation !== undefined && (await dependencies.satisfies(bundleOf(generation), requirement));
    /** The build at the fixed path, read from its own signature. */
    const runningBuild = async () => {
      const cdhash = (await dependencies.signature(active))?.cdhash;
      return cdhash !== undefined &&
        GENERATION_NAME.test(cdhash) &&
        (await dependencies.satisfies(active, requirement))
        ? cdhash
        : undefined;
    };
    const use = (note?: string): HelperInstallResult => ({
      kind: "found",
      path: active,
      ...(note ? { note } : {}),
    });

    const checkPeerLock = () =>
      inspectHelperPeerLock(input.root, dependencies.isProcessAlive, dependencies.bootTimeMs);
    let peerLockChecked = false;
    let cachedPeerLock: HelperPeerLockHolder | undefined;
    const peerLock = async () => {
      if (!peerLockChecked) {
        peerLockChecked = true;
        cachedPeerLock = await checkPeerLock();
      }
      return cachedPeerLock;
    };

    let running = await runningBuild();
    // Earlier versions ran the build that `current` names from its generation; it moves here once.
    const legacy = running === undefined ? await linked("current") : undefined;
    if (legacy !== undefined && (await valid(legacy))) {
      if (input.busy) return { kind: "found", path: bundleOf(legacy) };
      const holder = await peerLock();
      if (holder !== undefined)
        return { kind: "found", path: bundleOf(legacy), note: deferredByPeerNote(holder) };
      await move(bundleOf(legacy), active);
      await NodeFSP.rm(NodePath.join(generations, legacy), { recursive: true, force: true });
      running = legacy;
    }
    if (!input.busy && (await peerLock()) === undefined)
      await NodeFSP.rm(NodePath.join(input.root, "current"), { force: true });
    if (running !== undefined) {
      if (running === wanted) return use();
      if (input.busy || (await linked("rejected")) === wanted) return use();
      const holder = await peerLock();
      if (holder !== undefined) return use(deferredByPeerNote(holder));
    }
    // Busy with a copy that fails its check: the sealed one in GOAT.app is the only safe choice.
    if (input.busy) return { kind: "found", path: input.source };
    const preStageHolder = await peerLock();
    if (preStageHolder !== undefined)
      return { kind: "found", path: input.source, note: deferredByPeerNote(preStageHolder) };

    await NodeFSP.mkdir(generations, { recursive: true });
    const staging = await NodeFSP.mkdtemp(NodePath.join(generations, ".staging-"));
    let kept: string | undefined;
    try {
      const staged = NodePath.join(staging, HELPER_APP);
      await dependencies.copy(input.source, staged);
      if (
        (await dependencies.signature(staged))?.cdhash !== wanted ||
        !(await dependencies.satisfies(staged, requirement))
      )
        throw new Error("the copy in " + input.root + " does not match GOAT.app's");
      await dependencies.probe(staged, input.bundleId);
      // Re-check right before mutating active: a peer may have started a session during staging.
      const swapHolder = await checkPeerLock();
      if (swapHolder !== undefined) {
        return running !== undefined
          ? use(deferredByPeerNote(swapHolder))
          : { kind: "found", path: input.source, note: deferredByPeerNote(swapHolder) };
      }
      if (running !== undefined) {
        await move(active, bundleOf(running));
        kept = running;
      } else {
        const previous = await linked("previous");
        kept = previous !== wanted && (await valid(previous)) ? previous : undefined;
      }
      await point("previous", kept);
      await move(staged, active);
    } finally {
      await NodeFSP.rm(staging, { recursive: true, force: true });
    }
    for (const entry of await NodeFSP.readdir(generations))
      if (entry !== kept)
        await NodeFSP.rm(NodePath.join(generations, entry), { recursive: true, force: true });

    // A new code identity can lose grants; keep the build that still has them, as long as it
    // speaks this app's protocol and carries the same driver, so the host can still run it.
    if (kept !== undefined) {
      const after = await dependencies.grants(active, input.bundleId).catch(() => undefined);
      const before =
        after && after.accessibility && after.screenRecording
          ? undefined
          : await dependencies.grants(bundleOf(kept), input.bundleId).catch(() => undefined);
      if (
        before !== undefined &&
        lostGrant(before, after) &&
        (await dependencies.sameDriver(input.source, bundleOf(kept))) &&
        (await dependencies.probe(bundleOf(kept), input.bundleId).then(
          () => true,
          () => false,
        ))
      ) {
        // Re-check peer locks before rolling back: a peer may have started using active during probes.
        const rollbackHolder = await checkPeerLock();
        if (rollbackHolder !== undefined) {
          return use(deferredByPeerNote(rollbackHolder));
        }
        await move(active, bundleOf(wanted));
        await move(bundleOf(kept), active);
        await NodeFSP.rm(NodePath.join(generations, kept), { recursive: true, force: true });
        await point("previous", wanted);
        await point("rejected", wanted);
        return use(
          "The updated " +
            COMPUTER_USE_HELPER_NAME +
            " lost an Accessibility or Screen Recording grant the previous one holds, so the previous one keeps running until GOAT carries a newer helper.",
        );
      }
    }
    await point("rejected", undefined);
    return use();
  };

  // One install at a time: a second caller would otherwise prune the first one's directories.
  let queue: Promise<unknown> = Promise.resolve();
  return (input: HelperInstallInput): Promise<HelperInstallResult> => {
    const run = queue.then(() => install(input));
    queue = run.catch(() => undefined);
    return run;
  };
}

const execFileAsync = NodeUtil.promisify(NodeChildProcess.execFile);

/**
 * Runs a tool with a deadline and kills it when the deadline passes, so a stuck codesign or
 * ditto cannot hold the install queue, and with it every computer use start, forever.
 */
export const runBounded = (program: string, args: ReadonlyArray<string>, timeoutMs: number) =>
  execFileAsync(program, [...args], { timeout: timeoutMs, killSignal: "SIGKILL" });
const TOOL_DEADLINE_MS = 60_000;
const execFile = (program: string, args: ReadonlyArray<string>) =>
  runBounded(program, args, TOOL_DEADLINE_MS);

const helperInstallDependencies: HelperInstallDependencies = {
  signature: async (bundle) => {
    try {
      // codesign -d reports on stderr.
      const { stderr } = await execFile("codesign", ["-d", "--verbose=4", bundle]);
      const field = (name: string) =>
        new RegExp("^" + name + "=(.+)$", "mu").exec(stderr)?.[1]?.trim();
      const cdhash = field("CDHash");
      const team = field("TeamIdentifier");
      return cdhash ? { cdhash, team: team && team !== "not set" ? team : undefined } : undefined;
    } catch {
      return undefined;
    }
  },
  satisfies: (bundle, requirement) =>
    execFile("codesign", ["--verify", "--strict", "--deep", "-R=" + requirement, bundle]).then(
      () => true,
      () => false,
    ),
  // ditto keeps the bundle's layout and signature; dropping extended attributes keeps a
  // provenance or quarantine mark from following the copy to its new path.
  copy: async (from, to) => {
    await execFile("ditto", ["--noextattr", "--noqtn", from, to]);
  },
  sameDriver: async (bundle, other) => {
    const digest = async (path: string) =>
      NodeCrypto.createHash("sha256")
        .update(await NodeFSP.readFile(helperBundle(path, "").driverPath))
        .digest("hex");
    return (await digest(bundle)) === (await digest(other).catch(() => ""));
  },
  probe: async (bundle, bundleId) => {
    const session = await openHelperSession(
      spawnHelperProcess(helperBundle(bundle, bundleId).executable, "darwin"),
      bundleId,
    );
    await session.close();
  },
  grants: (bundle, bundleId) =>
    probeHelperGrants(
      spawnHelperProcess(helperBundle(bundle, bundleId).executable, "darwin"),
      bundleId,
      false,
    ),
};

const install = makeHelperInstaller(helperInstallDependencies);

/**
 * The helper bundle a build runs. Packaged Mac builds run the installed generation of the helper
 * in Contents/Helpers; dev builds run GOAT_CUA_HELPER_PATH in place.
 */
export async function resolveHelperBundle(input: {
  readonly isPackaged: boolean;
  readonly resourcesPath: string;
  readonly platform: NodeJS.Platform;
  readonly stateDir: string;
  readonly bundleId: string;
  readonly busy: boolean;
}): Promise<HelperInstallResult | { readonly kind: "absent" }> {
  const configured = input.isPackaged ? undefined : process.env.GOAT_CUA_HELPER_PATH?.trim();
  if (!input.isPackaged && !configured) return { kind: "absent" };
  // A set dev path must exist; only a packaged build with nothing at the helper's place falls back.
  if (input.platform === "win32")
    return classifyHelperBundle(
      configured || NodePath.join(input.resourcesPath, "computer-use-helper"),
      configured !== undefined,
      (path) => windowsHelperBundle(path, "").executable,
    );
  const found = await classifyHelperBundle(
    configured || NodePath.join(input.resourcesPath, "..", "Helpers", HELPER_APP),
    configured !== undefined,
  );
  if (found.kind !== "found" || !input.isPackaged) return found;
  return install({
    app: NodePath.resolve(input.resourcesPath, "..", ".."),
    source: found.path,
    bundleId: input.bundleId,
    root: NodePath.join(input.stateDir, "computer-use-helper"),
    busy: input.busy,
  }).catch((error: unknown) => ({
    kind: "found" as const,
    path: found.path,
    note:
      "Running " +
      COMPUTER_USE_HELPER_NAME +
      " from GOAT.app; installing it failed (" +
      ((error as NodeJS.ErrnoException).code ?? String(error)) +
      ").",
  }));
}
