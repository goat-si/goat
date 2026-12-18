import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  analyzeMobileKeepAliveAtoms,
  analyzeMobileUnpausedIntervals,
  analyzePerfGuardsInFile,
  analyzeRpcProtocolRaceFirst,
  analyzeSortComparatorDateParse,
  analyzeSqliteGuards,
  analyzeSyncCallbackCardsScan,
  analyzeUniffiStrongListeners,
  evaluatePerfGuards,
  formatPerfGuardReport,
  listPerfGuardRepoFiles,
  measurePerfGuards,
  PERF_GUARD_IDS,
  PERF_GUARDS_ALLOWLIST_FILE,
  shrinkPerfGuardAllowlist,
  type PerfGuardAllowlist,
  type PerfGuardAllowlistEntry,
  type PerfGuardFinding,
  type PerfGuardId,
  type PerfGuardRepo,
} from "./perf-guards.ts";

const repoRoot = NodePath.resolve(fileURLToPath(new URL(".", import.meta.url)), "../..");

function emptyAllowlist(): PerfGuardAllowlist {
  const guards = {} as Record<PerfGuardId, readonly PerfGuardAllowlistEntry[]>;
  for (const id of PERF_GUARD_IDS) guards[id] = [];
  return {
    baselineCommit: "00000000000",
    guards,
  };
}

function makeVirtualRepo(files: Readonly<Record<string, string>>): PerfGuardRepo {
  const keys = Object.keys(files).sort();
  return {
    files: keys,
    read: (file) => files[file],
  };
}

describe("perf-guards: Guard 1 (sqlite-wal-missing-pragmas)", () => {
  test("flags Rust and TS WAL open sites missing journal_size_limit or auto_vacuum", () => {
    const rustBothMissing = `
      pub fn open(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Ok(())
      }
    `;
    const both = analyzeSqliteGuards("crates/goat2-store/src/db.rs", rustBothMissing);
    assert.equal(both.length, 2);
    assert.equal(both.filter((f) => f.guard === "sqlite-wal-missing-pragmas").length, 2);

    const rustLimitOnly = `
      pub fn open(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
        Ok(())
      }
    `;
    const missingAutoVac = analyzeSqliteGuards("crates/goat2-store/src/db.rs", rustLimitOnly);
    assert.equal(missingAutoVac.length, 1);
    assert.match(missingAutoVac[0]?.detail ?? "", /auto_vacuum/);

    const rustCompliant = `
      pub fn open(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
        Ok(())
      }
    `;
    assert.equal(analyzeSqliteGuards("crates/goat2-store/src/db.rs", rustCompliant).length, 0);

    const tsMissing = `
      export async function initDb(db: { execAsync(sql: string): Promise<void> }) {
        await db.execAsync("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
      }
    `;
    assert.equal(analyzeSqliteGuards("apps/mobile/src/persistence/db.ts", tsMissing).length, 2);

    const tsCompliant = `
      export async function initDb(db: { execAsync(sql: string): Promise<void> }) {
        await db.execAsync("PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA journal_size_limit = 4194304;");
      }
    `;
    assert.equal(analyzeSqliteGuards("apps/mobile/src/persistence/db.ts", tsCompliant).length, 0);
  });

  test("ignores Rust comments and #[cfg(test)] blocks", () => {
    const rustDocAndTest = `
      //! Uses PRAGMA journal_mode = WAL in docs.
      pub fn noop() {}
      #[cfg(test)]
      mod tests {
        fn open() {
          let _ = "PRAGMA journal_mode = WAL";
        }
      }
    `;
    assert.equal(analyzeSqliteGuards("crates/goat2-store/src/db.rs", rustDocAndTest).length, 0);
  });
});

describe("perf-guards: Guard 2 (sqlite-length-cast-blob)", () => {
  test("flags LENGTH(CAST(... AS BLOB)) in Rust, TS, and SQL while allowing octet_length", () => {
    const rustSql = `
      pub fn bytes(conn: &Connection) -> i64 {
        let q = "SELECT SUM(length(CAST(key AS BLOB)) + LENGTH(CAST(value AS BLOB))) FROM kv";
        q.len() as i64
      }
    `;
    const rustFindings = analyzeSqliteGuards("crates/goat2-store/src/kv.rs", rustSql);
    assert.equal(rustFindings.filter((f) => f.guard === "sqlite-length-cast-blob").length, 2);

    const tsSql = `
      export const Q = \`SELECT LENGTH(CAST(payload AS BLOB)) AS bytes FROM cache\`;
    `;
    assert.equal(analyzeSqliteGuards("apps/mobile/src/persistence/cache.ts", tsSql).length, 1);

    const compliantSql = `
      export const Q = \`SELECT octet_length(payload) AS bytes FROM cache\`;
    `;
    assert.equal(analyzeSqliteGuards("apps/mobile/src/persistence/cache.ts", compliantSql).length, 0);
  });
});

describe("perf-guards: Guard 3 (mobile-unbounded-keepalive-atom)", () => {
  test("flags Atom.keepAlive inside Atom.family and allows singletons or non-keepAlive families", () => {
    const bad = `
      import { Atom } from "effect/reactivity";
      const leaked = Atom.family((id: string) => Atom.make(0).pipe(Atom.keepAlive));
      const direct = Atom.family((id: string) => Atom.keepAlive(Atom.make(id)));
    `;
    assert.equal(analyzeMobileKeepAliveAtoms("apps/mobile/src/state/detail.ts", bad).length, 2);

    const aliased = `
      import { family as mkFamily, keepAlive as pin } from "effect/reactivity/Atom";
      const leaked = mkFamily((id: string) => pin(id));
    `;
    assert.equal(analyzeMobileKeepAliveAtoms("apps/mobile/src/state/detail.ts", aliased).length, 1);

    const compliant = `
      import { Atom } from "effect/reactivity";
      const singleton = Atom.make(0).pipe(Atom.keepAlive);
      const bounded = Atom.family((id: string) => Atom.make(id));
    `;
    assert.equal(analyzeMobileKeepAliveAtoms("apps/mobile/src/state/detail.ts", compliant).length, 0);
  });
});

describe("perf-guards: Guard 4 (sort-comparator-date-parse)", () => {
  test("flags inline, named, and transitive Date.parse inside .sort()/.toSorted()", () => {
    const bad = `
      const parseTs = (iso: string) => Date.parse(iso);
      const compareByAt = (a: { at: string }, b: { at: string }) => parseTs(a.at) - parseTs(b.at);
      export function order(rows: Array<{ at: string }>) {
        rows.sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
        rows.toSorted((a, b) => parseTs(a.at) - parseTs(b.at));
        return rows.toSorted(compareByAt);
      }
    `;
    assert.equal(analyzeSortComparatorDateParse("packages/client-runtime/src/state/order.ts", bad).length, 3);

    const compliant = `
      export function order(rows: Array<{ at: string }>) {
        return rows
          .map((row) => ({ row, ms: Date.parse(row.at) }))
          .sort((a, b) => a.ms - b.ms)
          .map((entry) => entry.row);
      }
    `;
    assert.equal(analyzeSortComparatorDateParse("packages/client-runtime/src/state/order.ts", compliant).length, 0);
  });
});

describe("perf-guards: Guard 5 (sync-callback-cards-scan)", () => {
  test("flags direct, transitive, and *Delta Object.values(cards) scans", () => {
    const bad = `
      function scan(cards: Record<string, unknown>) {
        return Object.values(cards).length;
      }
      function onChange() {
        return scan(state.cards);
      }
      export function wire(client: { subscribe(cb: () => void): void }) {
        client.subscribe(onChange);
        useHostSelector((s) => Object.values(s.state.cards).length);
      }
      function cardsDelta(cards: Record<string, unknown>) {
        return Object.values(cards);
      }
    `;
    assert.equal(analyzeSyncCallbackCardsScan("apps/web/src/state/sync.ts", bad).length, 3);

    const compliant = `
      export function summarizeOnce(cards: Record<string, unknown>) {
        return Object.values(cards).length;
      }
      export function wire(client: { subscribe(cb: () => void): void }) {
        client.subscribe(() => Object.values(otherMap).length);
      }
    `;
    assert.equal(analyzeSyncCallbackCardsScan("apps/web/src/state/sync.ts", compliant).length, 0);
  });
});

describe("perf-guards: Guard 6 (uniffi-strong-self-listener)", () => {
  test("flags strong Swift self and Kotlin this listener calls while allowing weak proxies and comments", () => {
    const swiftBad = `
      final class Bridge {
        func start() throws {
          _ = try engine.subscribeActivity(listener: self)
          _ = try engine.subscribe(listener: self)
        }
      }
    `;
    assert.equal(
      analyzeUniffiStrongListeners("apps/mobile/modules/goat-pen-rs/ios/Bridge.swift", swiftBad).length,
      2,
    );

    const swiftGood = `
      // engine.subscribe(listener: self) in comment must not trigger
      final class Bridge {
        func start() throws {
          let proxy = WeakBridgeListener(self)
          _ = try engine.subscribeActivity(listener: proxy)
          _ = try engine.subscribe(listener: proxy)
        }
      }
    `;
    assert.equal(
      analyzeUniffiStrongListeners("apps/mobile/modules/goat-pen-rs/ios/Bridge.swift", swiftGood).length,
      0,
    );

    const ktBad = `
      class Bridge {
        fun start() {
          engine.subscribeActivity(this)
          engine.subscribe(this)
        }
      }
    `;
    assert.equal(
      analyzeUniffiStrongListeners(
        "apps/mobile/modules/goat-pen-rs/android/src/main/java/Bridge.kt",
        ktBad,
      ).length,
      2,
    );

    const ktGood = `
      class Bridge {
        fun start() {
          val proxy = WeakListener(this)
          engine.subscribeActivity(proxy)
          engine.subscribe(proxy)
        }
      }
    `;
    assert.equal(
      analyzeUniffiStrongListeners(
        "apps/mobile/modules/goat-pen-rs/android/src/main/java/Bridge.kt",
        ktGood,
      ).length,
      0,
    );
  });
});

describe("perf-guards: Guard 7 (rpc-protocol-racefirst-pull)", () => {
  test("flags Effect.raceFirst in packages/client-runtime/src/rpc/protocol.ts", () => {
    const bad = `
      export const wrap = (reader: any, expired: any) => ({
        ...reader,
        pull: reader.pull.pipe(Effect.raceFirst(Deferred.await(expired))),
      });
    `;
    assert.equal(
      analyzeRpcProtocolRaceFirst("packages/client-runtime/src/rpc/protocol.ts", bad).length,
      1,
    );

    const compliant = `
      export const wrap = (reader: any) => ({ ...reader, pull: reader.pull });
    `;
    assert.equal(
      analyzeRpcProtocolRaceFirst("packages/client-runtime/src/rpc/protocol.ts", compliant).length,
      0,
    );
  });
});

describe("perf-guards: Guard 8 (mobile-unpaused-setinterval)", () => {
  test("flags unpaused mobile intervals including active-only AppState refresh without clearInterval", () => {
    const unpausedEffect = `
      export function useTicker() {
        useEffect(() => {
          const id = setInterval(() => tick(), 1000);
          return () => clearInterval(id);
        }, []);
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/useTicker.ts", unpausedEffect).length,
      1,
    );

    const activeOnlyRefresh = `
      export function Screen() {
        useFocusEffect(useCallback(() => {
          const sub = AppState.addEventListener("change", (next) => {
            if (next === "active") refresh();
          });
          const id = setInterval(() => refresh(), 60_000);
          return () => { sub.remove(); clearInterval(id); };
        }, []));
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/Screen.tsx", activeOnlyRefresh).length,
      1,
    );

    const pausedWithHook = `
      export function useTicker() {
        const appActive = useAppActive();
        useEffect(() => {
          if (!appActive) return;
          const id = setInterval(() => tick(), 1000);
          return () => clearInterval(id);
        }, [appActive]);
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/useTicker.ts", pausedWithHook).length,
      0,
    );

    const pausedWithAppStateClear = `
      export function useTicker() {
        useEffect(() => {
          let id: ReturnType<typeof setInterval> | null = null;
          const sync = (next: string) => {
            if (id !== null) clearInterval(id);
            id = null;
            if (next === "active") id = setInterval(() => tick(), 1000);
          };
          const sub = AppState.addEventListener("change", sync);
          return () => { sub.remove(); if (id !== null) clearInterval(id); };
        }, []);
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/useTicker.ts", pausedWithAppStateClear).length,
      0,
    );
  });
});

describe("perf-guards: shrink-only allowlist evaluation and mutation proofs", () => {
  test("passes on exact allowlist match, fails on new violation, fails on stale entry, and refuses to raise", () => {
    const repo = makeVirtualRepo({
      "apps/mobile/src/state/a.ts": `import { Atom } from "effect/reactivity"; const f = Atom.family(() => Atom.make(0).pipe(Atom.keepAlive));`,
    });
    const measured = measurePerfGuards(repo);
    const allowlist: PerfGuardAllowlist = {
      ...emptyAllowlist(),
      guards: {
        ...emptyAllowlist().guards,
        "mobile-unbounded-keepalive-atom": [
          { file: "apps/mobile/src/state/a.ts", count: 1, reason: "baseline" },
        ],
      },
    };

    const passEval = evaluatePerfGuards(measured, allowlist, (f) => f in { "apps/mobile/src/state/a.ts": 1 });
    assert.equal(passEval.every((e) => e.status === "pass"), true);

    // Mutation 1: inject a second keepAlive into allowlisted file -> FAIL
    const regressedRepo = makeVirtualRepo({
      "apps/mobile/src/state/a.ts": `
        import { Atom } from "effect/reactivity";
        const f1 = Atom.family(() => Atom.make(0).pipe(Atom.keepAlive));
        const f2 = Atom.family(() => Atom.make(1).pipe(Atom.keepAlive));
      `,
    });
    const regressedMeasured = measurePerfGuards(regressedRepo);
    const regressedEval = evaluatePerfGuards(regressedMeasured, allowlist, () => true);
    const keepAliveReg = regressedEval.find((e) => e.id === "mobile-unbounded-keepalive-atom");
    assert.equal(keepAliveReg?.status, "fail");
    assert.equal(keepAliveReg?.newViolations.length, 1);
    assert.throws(
      () => shrinkPerfGuardAllowlist(regressedMeasured, allowlist, () => true),
      /refusing to raise perf-guard allowlist/,
    );

    // Mutation 2: fix the allowlisted file -> FAIL with stale entry, then --shrink succeeds
    const fixedRepo = makeVirtualRepo({
      "apps/mobile/src/state/a.ts": `import { Atom } from "effect/reactivity"; const f = Atom.family(() => Atom.make(0));`,
    });
    const fixedMeasured = measurePerfGuards(fixedRepo);
    const staleEval = evaluatePerfGuards(fixedMeasured, allowlist, () => true);
    const keepAliveStale = staleEval.find((e) => e.id === "mobile-unbounded-keepalive-atom");
    assert.equal(keepAliveStale?.status, "fail");
    assert.equal(keepAliveStale?.staleEntries.length, 1);
    assert.match(formatPerfGuardReport(staleEval, 5), /STALE/);

    const shrunk = shrinkPerfGuardAllowlist(fixedMeasured, allowlist, () => true);
    assert.equal(shrunk.guards["mobile-unbounded-keepalive-atom"].length, 0);
    const afterShrink = evaluatePerfGuards(fixedMeasured, shrunk, () => true);
    assert.equal(afterShrink.every((e) => e.status === "pass"), true);
  });

  test("mutation proof: every one of the 8 static guards fails on an injected regression against the live allowlist", () => {
    const allowlist = JSON.parse(
      NodeFS.readFileSync(NodePath.join(repoRoot, PERF_GUARDS_ALLOWLIST_FILE), "utf8"),
    ) as PerfGuardAllowlist;

    const files = listPerfGuardRepoFiles(repoRoot);
    const fileSet = new Set(files);
    const liveMeasured = measurePerfGuards({
      files,
      read: (file) => NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8"),
    });
    const liveEval = evaluatePerfGuards(liveMeasured, allowlist, (f) => fileSet.has(f));
    for (const ev of liveEval) {
      assert.equal(
        ev.status,
        "pass",
        `Expected live repo guard ${ev.id} to pass; got new=${ev.newViolations.length}, stale=${ev.staleEntries.length}`,
      );
    }

    // Inject one synthetic regression per guard and verify the evaluator fails that exact guard.
    const mutations: ReadonlyArray<{ readonly id: PerfGuardId; readonly file: string; readonly content: string }> = [
      {
        id: "sqlite-wal-missing-pragmas",
        file: "crates/goat2-synthetic/src/db.rs",
        content: `pub fn open(c: &Connection) { let _ = c.pragma_update(None, "journal_mode", "WAL"); }`,
      },
      {
        id: "sqlite-length-cast-blob",
        file: "crates/goat2-synthetic/src/q.rs",
        content: `pub const Q: &str = "SELECT LENGTH(CAST(body AS BLOB)) FROM items";`,
      },
      {
        id: "mobile-unbounded-keepalive-atom",
        file: "apps/mobile/src/state/syntheticLeak.ts",
        content: `import { Atom } from "effect/reactivity"; export const f = Atom.family(() => Atom.make(0).pipe(Atom.keepAlive));`,
      },
      {
        id: "sort-comparator-date-parse",
        file: "packages/client-runtime/src/state/syntheticSort.ts",
        content: `export const s = (xs: Array<{ t: string }>) => xs.sort((a, b) => Date.parse(a.t) - Date.parse(b.t));`,
      },
      {
        id: "sync-callback-cards-scan",
        file: "apps/web/src/state/syntheticSync.ts",
        content: `export const w = (c: { subscribe(fn: () => void): void }, cards: Record<string, unknown>) => c.subscribe(() => Object.values(cards));`,
      },
      {
        id: "uniffi-strong-self-listener",
        file: "apps/mobile/modules/goat-pen-rs/ios/SyntheticBridge.swift",
        content: `class B { func s() throws { _ = try engine.subscribe(listener: self) } }`,
      },
      {
        id: "rpc-protocol-racefirst-pull",
        file: "packages/client-runtime/src/rpc/protocol.ts",
        content: `export const p = (r: any, d: any) => ({ ...r, pull: r.pull.pipe(Effect.raceFirst(d)) });`,
      },
      {
        id: "mobile-unpaused-setinterval",
        file: "apps/mobile/src/features/synthetic/usePoll.ts",
        content: `export function usePoll() { useEffect(() => { const t = setInterval(() => {}, 1000); return () => clearInterval(t); }, []); }`,
      },
    ];

    for (const m of mutations) {
      const injected = analyzePerfGuardsInFile(m.file, m.content);
      assert.ok(injected.some((f) => f.guard === m.id), `Mutation failed to trigger ${m.id}`);
      const mutatedMeasured: Record<PerfGuardId, PerfGuardFinding[]> = {
        ...liveMeasured,
        [m.id]: [...liveMeasured[m.id], ...injected.filter((f) => f.guard === m.id)],
      };
      const mutatedEval = evaluatePerfGuards(mutatedMeasured, allowlist, (f) => fileSet.has(f) || f === m.file);
      const target = mutatedEval.find((e) => e.id === m.id);
      assert.equal(target?.status, "fail", `Allowlist evaluation did not fail on injected ${m.id}`);
      assert.ok((target?.newViolations.length ?? 0) >= 1, `Expected >=1 new violation for ${m.id}`);
    }
  });
});
