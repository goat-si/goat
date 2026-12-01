// @effect-diagnostics nodeBuiltinImport:off -- The installer is tested against real directories, links and renames.
import * as NodeFSP from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { assert, describe, it, vi } from "@effect/vitest";

import {
  acquireHelperPeerLock,
  HELPER_PEER_LOCKS_DIR,
  type HelperInstallDependencies,
  makeHelperInstaller,
  runBounded,
} from "./ComputerUseHelperInstall.ts";

const TEAM = "U9ATA49N28";
const ID = "si.goat.desktop.computer-use";
const APP = "GOAT Computer Use.app";

interface FakeSignature {
  readonly cdhash: string;
  readonly team?: string;
  readonly identifier?: string;
  readonly granted?: boolean;
  /** Overrides granted per grant. */
  readonly grants?: { readonly accessibility: boolean; readonly screenRecording: boolean };
  /** Stands for the bundled cua-driver's bytes; generations compare it. */
  readonly driver?: string;
  readonly hello?: boolean;
}

/** A bundle whose "signature" is a JSON file codesign would otherwise read from the seal. */
async function bundle(path: string, signature: FakeSignature) {
  await NodeFSP.mkdir(NodePath.join(path, "Contents", "MacOS"), { recursive: true });
  await NodeFSP.writeFile(
    NodePath.join(path, "Contents", "signature.json"),
    JSON.stringify(signature),
  );
}
const read = async (path: string): Promise<FakeSignature | undefined> =>
  NodeFSP.readFile(NodePath.join(path, "Contents", "signature.json"), "utf8").then(
    (text) => JSON.parse(text) as FakeSignature,
    () => undefined,
  );

async function fixture() {
  const dir = await NodeFSP.mkdtemp(NodePath.join(NodeOS.tmpdir(), "goat-helper-install-"));
  const app = NodePath.join(dir, "GOAT.app");
  const source = NodePath.join(app, "Contents", "Helpers", APP);
  const root = NodePath.join(dir, "state", "computer-use-helper");
  await bundle(app, { cdhash: "app", team: TEAM, identifier: "si.goat.desktop" });
  const copies: string[] = [];
  /** While set, every hello waits for it, so a test can hold one install in the middle. */
  let helloGate: Promise<void> | undefined;
  let onHelloEnter: (() => void) | undefined;
  let grantsGate: Promise<void> | undefined;
  let onGrantsEnter: (() => void) | undefined;
  let bootTime = 0;
  const livePids = new Set<number>();
  const dependencies: HelperInstallDependencies = {
    signature: async (path) => {
      const signature = await read(path);
      return signature ? { cdhash: signature.cdhash, team: signature.team } : undefined;
    },
    satisfies: async (path, requirement) => {
      const signature = await read(path);
      return (
        signature?.team !== undefined &&
        requirement.includes('"' + signature.team + '"') &&
        requirement.endsWith('identifier "' + (signature.identifier ?? ID) + '"')
      );
    },
    copy: async (from, to) => {
      copies.push(from);
      await NodeFSP.cp(from, to, { recursive: true });
    },
    probe: async (path) => {
      onHelloEnter?.();
      await helloGate;
      if ((await read(path))?.hello === false) throw new Error("no hello");
    },
    sameDriver: async (path, other) =>
      ((await read(path))?.driver ?? "d1") === ((await read(other))?.driver ?? "d1"),
    grants: async (path) => {
      onGrantsEnter?.();
      await grantsGate;
      const signature = await read(path);
      const granted = signature?.granted ?? true;
      return signature?.grants ?? { accessibility: granted, screenRecording: granted };
    },
    isProcessAlive: (pid) => livePids.has(pid),
    bootTimeMs: () => bootTime,
  };
  return {
    [Symbol.asyncDispose]: () => NodeFSP.rm(dir, { recursive: true, force: true }),
    dir,
    app,
    root,
    copies,
    livePids,
    dependencies,
    install: makeHelperInstaller(dependencies),
    setBootTimeMs: (ms: number) => {
      bootTime = ms;
    },
    holdGrants: (gate: Promise<void> | undefined, onEnter?: () => void) => {
      grantsGate = gate;
      onGrantsEnter = onEnter;
    },
    ship: (signature: Omit<FakeSignature, "team"> & { readonly team?: string }) =>
      NodeFSP.rm(source, { recursive: true, force: true }).then(() =>
        bundle(source, { team: TEAM, ...signature }),
      ),
    input: (busy = false) => ({ app, source, bundleId: ID, root, busy }),
    link: (name: string) =>
      NodeFSP.readlink(NodePath.join(root, name)).then(NodePath.basename, () => undefined),
    generations: () =>
      NodeFSP.readdir(NodePath.join(root, "generations")).then(
        (names) => names.sort(),
        () => [],
      ),
    locks: () =>
      NodeFSP.readdir(NodePath.join(root, HELPER_PEER_LOCKS_DIR)).then(
        (names) => names.sort(),
        () => [],
      ),
    fresh: () => makeHelperInstaller(dependencies),
    holdHello: (gate: Promise<void> | undefined, onEnter?: () => void) => {
      helloGate = gate;
      onHelloEnter = onEnter;
    },
    bundleAt: (generation: string) => NodePath.join(root, "generations", generation, APP),
    active: NodePath.join(root, APP),
    /** The cdhash of the build at the fixed path. */
    running: () => read(NodePath.join(root, APP)).then((signature) => signature?.cdhash),
    /** A generation as earlier versions left it, holding a build they ran in place. */
    legacy: (generation: string) =>
      bundle(NodePath.join(root, "generations", generation, APP), {
        cdhash: generation,
        team: TEAM,
      }),
    linkTo: (name: string, generation: string) =>
      NodeFSP.symlink(NodePath.join("generations", generation), NodePath.join(root, name)),
  };
}

describe("ComputerUseHelperInstall", () => {
  it("installs a build once at the fixed path, then runs it without copying again", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    const first = await f.install(f.input());
    assert.deepEqual(first, { kind: "found", path: f.active });
    assert.equal(await f.running(), "g1");
    assert.isUndefined(await f.link("previous"));
    assert.deepEqual(await f.generations(), []);
    // A new process, as after relaunching GOAT, finds it installed.
    assert.deepEqual(await f.fresh()(f.input()), first);
    assert.lengthOf(f.copies, 1);
  });

  it("runs every build from the same path, so path-keyed screen capture approvals survive updates (#2175)", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    const first = await f.install(f.input());
    await f.ship({ cdhash: "g2" });
    const second = await f.install(f.input());
    assert.deepEqual(second, first);
    assert.equal(await f.running(), "g2");
  });

  it("switches to a new build, keeps the last one for rollback and prunes older ones", async () => {
    await using f = await fixture();
    for (const cdhash of ["g1", "g2", "g3"]) {
      await f.ship({ cdhash });
      await f.install(f.input());
    }
    assert.equal(await f.running(), "g3");
    assert.equal(await f.link("previous"), "g2");
    assert.deepEqual(await f.generations(), ["g2"]);
  });

  it("defers the swap while a helper runs, then swaps once it stopped", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2" });
    assert.deepEqual(await f.install(f.input(true)), { kind: "found", path: f.active });
    assert.equal(await f.running(), "g1");
    assert.lengthOf(f.copies, 1);
    await f.install(f.input(false));
    assert.equal(await f.running(), "g2");
    assert.equal(await f.link("previous"), "g1");
  });

  it("replaces an installed copy that no longer meets GOAT's team and identifier, even after it was used", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    // The same installer that just checked it: having used a build proves nothing later.
    await bundle(f.active, { cdhash: "g1", team: "OTHERTEAM1" });
    assert.deepEqual(await f.install(f.input()), { kind: "found", path: f.active });
    assert.equal((await read(f.active))?.team, TEAM);
    // Busy, a tampered copy is never used: the sealed copy in GOAT.app runs instead.
    await bundle(f.active, { cdhash: "g1", team: "OTHERTEAM1" });
    assert.deepEqual(await f.install(f.input(true)), {
      kind: "found",
      path: NodePath.join(f.app, "Contents", "Helpers", APP),
    });
  });

  it("runs installs one at a time, so a second caller never removes the first one's build", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    let release!: () => void;
    f.holdHello(new Promise<void>((resolve) => (release = resolve)));
    const first = f.install(f.input());
    const second = f.install(f.input());
    release();
    f.holdHello(undefined);
    const results = await Promise.all([first, second]);
    for (const result of results) assert.deepEqual(result, { kind: "found", path: f.active });
    assert.equal(await f.running(), "g1");
    assert.deepEqual(await f.generations(), []);
    assert.lengthOf(f.copies, 1);
  });

  it("moves a build an earlier version ran from its generation to the fixed path, without copying it", async () => {
    await using f = await fixture();
    await f.legacy("g0");
    await f.legacy("g1");
    await f.linkTo("previous", "g0");
    await f.linkTo("current", "g1");
    await f.ship({ cdhash: "g1" });
    // While that helper runs it keeps its old path.
    assert.deepEqual(await f.install(f.input(true)), { kind: "found", path: f.bundleAt("g1") });
    assert.deepEqual(await f.install(f.input()), { kind: "found", path: f.active });
    assert.equal(await f.running(), "g1");
    assert.lengthOf(f.copies, 0);
    assert.isUndefined(await f.link("current"));
    assert.equal(await f.link("previous"), "g0");
    await f.ship({ cdhash: "g2" });
    await f.install(f.input());
    assert.equal(await f.running(), "g2");
    assert.equal(await f.link("previous"), "g1");
    assert.deepEqual(await f.generations(), ["g1"]);
  });

  it("ignores a current link that does not name one of its generations", async () => {
    await using f = await fixture();
    await NodeFSP.mkdir(f.root, { recursive: true });
    await NodeFSP.symlink("/nonexistent/elsewhere/g1", NodePath.join(f.root, "current"));
    await f.ship({ cdhash: "g1" });
    assert.deepEqual(await f.install(f.input()), { kind: "found", path: f.active });
    assert.equal(await f.running(), "g1");
    assert.isUndefined(await f.link("current"));
  });

  it("leaves the running build in place when the new one does not answer hello", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2", hello: false });
    const failed = await f.install(f.input()).then(
      () => undefined,
      (error: Error) => error.message,
    );
    assert.equal(failed, "no hello");
    assert.equal(await f.running(), "g1");
    assert.deepEqual(await f.generations(), []);
  });

  it("rolls back a build that lost a grant its predecessor had to the same path, and does not retry it", async () => {
    await using f = await fixture();
    // The old build held only Accessibility; losing that one grant is enough.
    await f.ship({ cdhash: "g1", grants: { accessibility: true, screenRecording: false } });
    const first = await f.install(f.input());
    await f.ship({ cdhash: "g2", granted: false });
    const result = await f.install(f.input());
    assert.equal(result.kind === "found" && result.path, first.kind === "found" && first.path);
    assert.match(result.kind === "found" ? (result.note ?? "") : "", /lost an Accessibility/);
    assert.equal(await f.running(), "g1");
    assert.equal(await f.link("previous"), "g2");
    assert.equal(await f.link("rejected"), "g2");
    const copies = f.copies.length;
    await f.fresh()(f.input());
    assert.lengthOf(f.copies, copies);
    // A later build moves forward again.
    await f.ship({ cdhash: "g3", granted: true });
    await f.install(f.input());
    assert.equal(await f.running(), "g3");
    assert.isUndefined(await f.link("rejected"));
  });

  it("copies a rejected build again once its directory is gone, and checks its grants again", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1", granted: true });
    await f.install(f.input());
    await f.ship({ cdhash: "g2", granted: false });
    await f.install(f.input());
    assert.equal(await f.link("rejected"), "g2");
    await NodeFSP.rm(NodePath.join(f.root, "generations", "g2"), { recursive: true });
    const copies = f.copies.length;
    await f.install(f.input());
    assert.lengthOf(f.copies, copies + 1);
    // Still without its grants, so the previous build keeps running.
    assert.equal(await f.running(), "g1");
    assert.equal(await f.link("rejected"), "g2");
  });

  it("kills a tool that outlives its deadline instead of waiting on it", async () => {
    // A Node child that never exits on its own, so the test runs on every platform.
    const failure = await runBounded(
      process.execPath,
      ["-e", "setInterval(() => {}, 1000)"],
      200,
    ).then(
      () => undefined,
      (error: NodeJS.ErrnoException & { killed?: boolean; signal?: string }) => error,
    );
    assert.isTrue(failure?.killed);
    assert.equal(failure?.signal, "SIGKILL");
  });

  it("keeps a new build that lost grants when the previous one carries another driver", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1", granted: true, driver: "0.36" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2", granted: false, driver: "0.37" });
    const result = await f.install(f.input());
    // The host would refuse the old driver, so rolling back would leave computer use broken.
    assert.deepEqual(result, { kind: "found", path: f.active });
    assert.equal(await f.running(), "g2");
    assert.isUndefined(await f.link("rejected"));
  });

  it("runs an ad-hoc build's helper in place and refuses a helper signed for another app", async () => {
    await using f = await fixture();
    await bundle(f.app, { cdhash: "app" });
    await f.ship({ cdhash: "g1" });
    assert.deepEqual(await f.install(f.input()), {
      kind: "found",
      path: NodePath.join(f.app, "Contents", "Helpers", APP),
    });
    assert.deepEqual(await NodeFSP.readdir(f.dir), ["GOAT.app"]);

    await using g = await fixture();
    await g.ship({ cdhash: "g1", identifier: "si.goat.desktop.nightly.computer-use" });
    assert.equal((await g.install(g.input())).kind, "unusable");
  });

  it("defers the swap while an active peer holds a lock, then swaps once the peer releases it", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2" });

    f.livePids.add(4242);
    const lock = await acquireHelperPeerLock(f.root, { pid: 4242, owner: "goat2" });
    const deferred = await f.install(f.input());
    assert.equal(deferred.kind, "found");
    if (deferred.kind === "found") {
      assert.equal(deferred.path, f.active);
      assert.match(deferred.note ?? "", /Deferred updating .*goat2, pid 4242/);
    }
    assert.equal(await f.running(), "g1");
    assert.lengthOf(f.copies, 1);

    await lock.release();
    const swapped = await f.install(f.input());
    assert.deepEqual(swapped, { kind: "found", path: f.active });
    assert.equal(await f.running(), "g2");
    assert.equal(await f.link("previous"), "g1");
  });

  it("cleans up a stale peer lock and proceeds with the swap", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2" });

    // PID 9999 is not in livePids, so its lock is stale.
    await acquireHelperPeerLock(f.root, { pid: 9999, owner: "goat2" });
    assert.lengthOf(await f.locks(), 1);

    const swapped = await f.install(f.input());
    assert.deepEqual(swapped, { kind: "found", path: f.active });
    assert.equal(await f.running(), "g2");
    assert.equal(await f.link("previous"), "g1");
    assert.deepEqual(await f.locks(), []);
  });

  it("defers the swap if a peer acquires a lock while a new build is staging", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2" });

    let enteredProbe!: () => void;
    const probeStarted = new Promise<void>((resolve) => (enteredProbe = resolve));
    let releaseProbe!: () => void;
    f.holdHello(new Promise<void>((resolve) => (releaseProbe = resolve)), enteredProbe);

    const pendingInstall = f.install(f.input());
    await probeStarted;

    f.livePids.add(5150);
    const lock = await acquireHelperPeerLock(f.root, { pid: 5150, owner: "goat2" });
    releaseProbe();
    f.holdHello(undefined);

    const result = await pendingInstall;
    assert.equal(result.kind, "found");
    if (result.kind === "found") {
      assert.equal(result.path, f.active);
      assert.match(result.note ?? "", /Deferred updating .*goat2, pid 5150/);
    }
    assert.equal(await f.running(), "g1");
    assert.deepEqual(await f.generations(), []);
    await lock.release();
  });

  it("fails safe and defers the swap when a peer lock file cannot be parsed", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2" });

    const locksDir = NodePath.join(f.root, HELPER_PEER_LOCKS_DIR);
    await NodeFSP.mkdir(locksDir, { recursive: true });
    await NodeFSP.writeFile(NodePath.join(locksDir, "corrupt.lock"), "not-a-pid");

    const deferred = await f.install(f.input());
    assert.equal(deferred.kind, "found");
    if (deferred.kind === "found") {
      assert.equal(deferred.path, f.active);
      assert.match(deferred.note ?? "", /Deferred updating .*holds its lock/);
    }
    assert.equal(await f.running(), "g1");
    assert.deepEqual(await f.locks(), ["corrupt.lock"]);
  });

  it("defers grant-loss rollback if a peer acquires a lock during helper grant probes", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1", granted: true });
    await f.install(f.input());
    await f.ship({ cdhash: "g2", granted: false });

    let enteredGrants!: () => void;
    const grantsStarted = new Promise<void>((resolve) => (enteredGrants = resolve));
    let releaseGrants!: () => void;
    f.holdGrants(new Promise<void>((resolve) => (releaseGrants = resolve)), enteredGrants);

    const pendingInstall = f.install(f.input());
    await grantsStarted;

    f.livePids.add(6160);
    const lock = await acquireHelperPeerLock(f.root, { pid: 6160, owner: "goat2" });
    releaseGrants();
    f.holdGrants(undefined);

    const result = await pendingInstall;
    assert.equal(result.kind, "found");
    if (result.kind === "found") {
      assert.equal(result.path, f.active);
      assert.match(result.note ?? "", /Deferred updating .*goat2, pid 6160/);
    }
    assert.equal(await f.running(), "g2");
    assert.isUndefined(await f.link("rejected"));
    await lock.release();
  });

  it("prunes peer locks written before the last system boot even when the PID is reused", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2" });

    f.livePids.add(4242);
    const lock = await acquireHelperPeerLock(f.root, { pid: 4242, owner: "goat2" });
    // Simulate a lock written at epoch 1_000_000s before a reboot at 2_000_000s.
    await NodeFSP.utimes(lock.path, 1_000_000, 1_000_000);
    f.setBootTimeMs(2_000_000_000);

    const swapped = await f.install(f.input());
    assert.deepEqual(swapped, { kind: "found", path: f.active });
    assert.equal(await f.running(), "g2");
    assert.deepEqual(await f.locks(), []);
  });

  it("treats EPERM from default signal-0 liveness probing as a stale recycled PID", async () => {
    await using f = await fixture();
    await f.ship({ cdhash: "g1" });
    await f.install(f.input());
    await f.ship({ cdhash: "g2" });

    await acquireHelperPeerLock(f.root, { pid: 1, owner: "goat2" });
    const eperm = Object.assign(new Error("Operation not permitted"), { code: "EPERM" });
    using _killSpy = vi.spyOn(process, "kill").mockImplementation(() => {
      throw eperm;
    });
    const { isProcessAlive: _ignored, ...depsWithDefaultProbe } = f.dependencies;
    const installWithDefaultProbe = makeHelperInstaller(depsWithDefaultProbe);

    const swapped = await installWithDefaultProbe(f.input());
    assert.deepEqual(swapped, { kind: "found", path: f.active });
    assert.equal(await f.running(), "g2");
    assert.deepEqual(await f.locks(), []);
  });
});
