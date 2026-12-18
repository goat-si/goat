import assert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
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
  test("checks per opening function in Rust and TS, including helper calls and appending to a compliant file", () => {
    const rustBothMissing = `
      pub fn open(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Ok(())
      }
    `;
    const both = analyzeSqliteGuards("crates/goat2-store/src/db.rs", rustBothMissing);
    assert.equal(both.length, 2);

    const rustHelperCompliant = `
      fn configure_pragmas(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
        Ok(())
      }
      pub fn open_good(conn: &Connection) -> Result<()> {
        configure_pragmas(conn)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Ok(())
      }
      pub fn open_bad(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Ok(())
      }
    `;
    const mixed = analyzeSqliteGuards("crates/goat2-store/src/db.rs", rustHelperCompliant);
    assert.equal(mixed.length, 2);
    assert.ok(mixed.every((f) => f.site.includes("#wal:open_bad:")));

    // Appending an unconfigured WAL open function to a real compliant file must still fail.
    const realMailboxPath = "crates/goat2-host-mcp/src/external_mailbox/mod.rs";
    const realMailbox = NodeFS.readFileSync(NodePath.join(repoRoot, realMailboxPath), "utf8");
    assert.equal(analyzeSqliteGuards(realMailboxPath, realMailbox).length, 0);
    const mutatedMailbox = `${realMailbox}\npub fn open_unconfigured(conn: &rusqlite::Connection) -> rusqlite::Result<()> {\n  conn.pragma_update(None, "journal_mode", "WAL")?;\n  Ok(())\n}\n`;
    const mailboxFindings = analyzeSqliteGuards(realMailboxPath, mutatedMailbox);
    assert.equal(mailboxFindings.length, 2);
    assert.ok(mailboxFindings.every((f) => f.site.includes("#wal:open_unconfigured:")));

    // Removing both auto_vacuum writes from real external_mailbox/mod.rs (leaving reads & diagnostics) must fail.
    const noAutoVacWrites = realMailbox.replaceAll(
      'conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")',
      'Ok::<(), rusqlite::Error>(())',
    );
    const removedAutoVacFindings = analyzeSqliteGuards(realMailboxPath, noAutoVacWrites);
    assert.equal(removedAutoVacFindings.length, 1);
    assert.equal(
      removedAutoVacFindings[0]?.site,
      `${realMailboxPath}#wal:init_connection:auto_vacuum`,
    );

    // Quoted PRAGMA journal_mode = 'wal' and embedded SQL comments inside Rust/TS strings.
    const rustQuotedAndCommented = `
      pub fn open(conn: &Connection) -> Result<()> {
        conn.execute_batch("
          -- PRAGMA auto_vacuum = INCREMENTAL;
          /* PRAGMA journal_size_limit = 4096; */
          PRAGMA journal_mode = 'wal';
        ")?;
        Ok(())
      }
    `;
    assert.equal(analyzeSqliteGuards("crates/goat2-store/src/quoted.rs", rustQuotedAndCommented).length, 2);

    // TS per-function check: a good function cannot mask an unconfigured sibling function.
    const tsMixed = `
      export async function openGood(db: { execAsync(sql: string): Promise<void> }) {
        await db.execAsync("PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA journal_size_limit = 4194304;");
      }
      export async function openBad(db: { execAsync(sql: string): Promise<void> }) {
        await db.execAsync("PRAGMA journal_mode = WAL;");
      }
    `;
    const tsFindings = analyzeSqliteGuards("apps/mobile/src/persistence/db.ts", tsMixed);
    assert.equal(tsFindings.length, 2);
    assert.ok(tsFindings.every((f) => f.site.includes("#wal:openBad:")));

    // .sql WAL check with comment masking.
    const sqlUnconfigured = `
      -- PRAGMA auto_vacuum = INCREMENTAL;
      /* PRAGMA journal_size_limit = 1024; */
      PRAGMA journal_mode = WAL;
    `;
    assert.equal(analyzeSqliteGuards("crates/goat2-store/src/init.sql", sqlUnconfigured).length, 2);

    // Three-file sibling Rust fixture: `use first::configure;` must NOT match unrelated
    // `second.rs::configure` by bare function name.
    const threeFileRepo = makeVirtualRepo({
      "crates/goat2-store/src/pkg/mod.rs": `
        mod first;
        mod second;
        use first::configure;
        pub fn open(conn: &Connection) -> Result<()> {
          configure(conn)?;
          conn.pragma_update(None, "journal_mode", "WAL")?;
          Ok(())
        }
      `,
      "crates/goat2-store/src/pkg/first.rs": `
        pub fn configure(conn: &Connection) -> Result<()> {
          conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
          Ok(())
        }
      `,
      "crates/goat2-store/src/pkg/second.rs": `
        pub fn configure(conn: &Connection) -> Result<()> {
          conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
          Ok(())
        }
      `,
    });
    const threeFileWal = measurePerfGuards(threeFileRepo)["sqlite-wal-missing-pragmas"];
    assert.equal(threeFileWal.length, 1);
    assert.ok(threeFileWal[0]?.site.endsWith(":auto_vacuum"));
  });

  test("resolves cross-crate sqlite_space helpers by verifying actual pragma writes in their bodies", () => {
    const crossCrateRepo = makeVirtualRepo({
      "crates/goat2-host-kit/src/sqlite_space.rs": `
        pub fn prefer_incremental(conn: &Connection) -> Result<()> {
          conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
          Ok(())
        }
        pub fn noop(conn: &Connection) -> Result<()> {
          let _ = conn.pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i64>(0))?;
          Ok(())
        }
      `,
      "crates/goat2-host-bot/src/bot/proactive/store.rs": `
        use goat2_host_kit::sqlite_space;
        fn prefer_incremental(_conn: &Connection) -> Result<()> { Ok(()) }
        pub fn connect_good(conn: &Connection) -> Result<()> {
          sqlite_space::prefer_incremental(conn)?;
          conn.pragma_update(None, "journal_mode", "WAL")?;
          conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
          Ok(())
        }
        pub fn connect_noop(conn: &Connection) -> Result<()> {
          sqlite_space::noop(conn)?;
          conn.pragma_update(None, "journal_mode", "WAL")?;
          conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
          Ok(())
        }
        pub fn connect_local_shadow(conn: &Connection) -> Result<()> {
          prefer_incremental(conn)?;
          conn.pragma_update(None, "journal_mode", "WAL")?;
          conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
          Ok(())
        }
      `,
    });
    const findings = measurePerfGuards(crossCrateRepo)["sqlite-wal-missing-pragmas"];
    assert.deepEqual(
      findings.map((f) => f.site).sort(),
      [
        "crates/goat2-host-bot/src/bot/proactive/store.rs#wal:connect_local_shadow:auto_vacuum",
        "crates/goat2-host-bot/src/bot/proactive/store.rs#wal:connect_noop:auto_vacuum",
      ],
    );

    // Cross-crate collision guard: importing `crate_a::sqlite_space` must never resolve
    // a pragma-writing `noop` from an unrelated `crate_b::sqlite_space`.
    const collisionRepo = makeVirtualRepo({
      "crates/crate-a/src/sqlite_space.rs": `
        pub fn noop(_conn: &Connection) -> Result<()> { Ok(()) }
      `,
      "crates/crate-b/src/sqlite_space.rs": `
        pub fn noop(conn: &Connection) -> Result<()> {
          conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
          Ok(())
        }
      `,
      "crates/goat2-caller/src/store.rs": `
        use crate_a::sqlite_space;
        pub fn connect(conn: &Connection) -> Result<()> {
          sqlite_space::noop(conn)?;
          conn.pragma_update(None, "journal_mode", "WAL")?;
          conn.pragma_update(None, "journal_size_limit", 4_194_304)?;
          Ok(())
        }
      `,
    });
    const collisionFindings = measurePerfGuards(collisionRepo)["sqlite-wal-missing-pragmas"];
    assert.deepEqual(
      collisionFindings.map((f) => f.site),
      ["crates/goat2-caller/src/store.rs#wal:connect:auto_vacuum"],
    );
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
  test("flags simple and nested LENGTH(CAST(... AS BLOB)), ignores SQL comments, allows octet_length", () => {
    const rustSql = `
      pub fn bytes(conn: &Connection) -> i64 {
        let q = "SELECT SUM(length(CAST(COALESCE(key, '') AS BLOB)) + LENGTH(CAST(value AS BLOB))) FROM kv";
        q.len() as i64
      }
    `;
    const rustFindings = analyzeSqliteGuards("crates/goat2-store/src/kv.rs", rustSql);
    assert.equal(rustFindings.filter((f) => f.guard === "sqlite-length-cast-blob").length, 2);

    const sqlWithComment = `
      -- LENGTH(CAST(commented AS BLOB)) must be ignored
      /* LENGTH(CAST(block_comment AS BLOB)) */
      SELECT LENGTH(CAST(TRIM(payload) AS BLOB)) FROM cache;
    `;
    const sqlFindings = analyzeSqliteGuards("crates/goat2-store/src/query.sql", sqlWithComment);
    assert.equal(sqlFindings.length, 1);

    const compliantSql = `
      export const Q = \`SELECT octet_length(payload) AS bytes FROM cache\`;
    `;
    assert.equal(analyzeSqliteGuards("apps/mobile/src/persistence/cache.ts", compliantSql).length, 0);
  });
});

describe("perf-guards: Guard 3 (mobile-unbounded-keepalive-atom)", () => {
  test("flags inline, direct, aliased, and named-factory Atom.keepAlive inside Atom.family", () => {
    const bad = `
      import { Atom } from "effect/reactivity";
      const makeDetail = (id: string) => Atom.make(id).pipe(Atom.keepAlive);
      const leaked = Atom.family((id: string) => Atom.make(0).pipe(Atom.keepAlive));
      const direct = Atom.family((id: string) => Atom.keepAlive(Atom.make(id)));
      const named = Atom.family(makeDetail);
    `;
    assert.equal(analyzeMobileKeepAliveAtoms("apps/mobile/src/state/detail.ts", bad).length, 3);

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
  test("flags inline/named/transitive Date.parse and respects lexical scope boundaries", () => {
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

    // Lexical scoping: inner clean `compare` must not collide with an outer Date.parse `compare`.
    const scoped = `
      function outer() {
        const compare = (a: { at: string }, b: { at: string }) => Date.parse(a.at) - Date.parse(b.at);
        return compare;
      }
      export function cleanSort(rows: Array<{ ms: number }>) {
        const compare = (a: { ms: number }, b: { ms: number }) => a.ms - b.ms;
        return rows.toSorted(compare);
      }
    `;
    assert.equal(analyzeSortComparatorDateParse("packages/client-runtime/src/state/order.ts", scoped).length, 0);
  });
});

describe("perf-guards: Guard 5 (sync-callback-cards-scan)", () => {
  test("flags subscribe (1st & 2nd arg), React.useSyncExternalStore, useHostSelector, and arrow *Delta scans", () => {
    const bad = `
      function scan(cards: Record<string, unknown>) {
        return Object.values(cards).length;
      }
      function onChange() {
        return scan(state.cards);
      }
      export function wire(client: { subscribe(cb: () => void): void }, reg: { subscribe(a: unknown, cb: () => void): void }) {
        client.subscribe(onChange);
        reg.subscribe(myAtom, () => Object.values(state.cards));
        React.useSyncExternalStore(sub, () => Object.values(state.cards).length);
        useHostSelector((s) => Object.values(s.state.cards).length);
      }
      const cardsDelta = (cards: Record<string, unknown>) => Object.values(cards);
    `;
    assert.equal(analyzeSyncCallbackCardsScan("apps/web/src/state/sync.ts", bad).length, 5);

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
  test("flags direct self/this while allowing self.weakProxy, this.weakProxy, and comments", () => {
    const swiftBad = `
      final class Bridge {
        func start() throws {
          let alias = self
          _ = try engine.subscribeActivity(listener: self)
          _ = try engine.subscribe(listener: alias)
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
          _ = try engine.subscribeActivity(listener: self.weakProxy)
          _ = try engine.subscribe(listener: self.weakProxy)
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
          val listener = this
          engine.subscribeActivity(this)
          engine.subscribe(listener)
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
          engine.subscribeActivity(this.weakProxy)
          engine.subscribe(this.weakProxy)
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
  test("flags direct, standalone, piped, and aliased reader.pull raceFirst while ignoring unrelated handshake races", () => {
    const badDirect = `
      import * as Effect from "effect/Effect";
      export const wrap = (reader: any, expired: any) => ({
        ...reader,
        pull: reader.pull.pipe(Effect.raceFirst(Deferred.await(expired))),
      });
    `;
    assert.equal(
      analyzeRpcProtocolRaceFirst("packages/client-runtime/src/rpc/protocol.ts", badDirect).length,
      1,
    );

    const badStandaloneAndAliased = `
      import { raceFirst as race } from "effect/Effect";
      export const wrap = (reader: any, expired: any) => {
        const nextFrame = reader.pull;
        const a = Effect.raceFirst(reader.pull, expired);
        const b = race(nextFrame, expired);
        return [a, b];
      };
    `;
    assert.equal(
      analyzeRpcProtocolRaceFirst("packages/client-runtime/src/rpc/protocol.ts", badStandaloneAndAliased).length,
      2,
    );

    // Unrelated raceFirst inside Effect.gen beside a compliant reader.pull must NOT be flagged.
    const unrelatedInReaderGen = `
      import * as Effect from "effect/Effect";
      export const socket = {
        reader: Effect.gen(function* () {
          const reader = yield* base.reader;
          yield* Effect.raceFirst(handshake, timeout);
          return { ...reader, pull: reader.pull };
        }),
      };
    `;
    assert.equal(
      analyzeRpcProtocolRaceFirst("packages/client-runtime/src/rpc/protocol.ts", unrelatedInReaderGen).length,
      0,
    );
  });
});

describe("perf-guards: Guard 8 (mobile-unpaused-setinterval)", () => {
  test("requires real AST foreground gating or AppState clear of the exact timer (rejects deps-only, comments, wrong timer)", () => {
    // Deps-only [appActive] without actual condition must FAIL.
    const depsOnly = `
      export function useTicker(appActive: boolean) {
        useEffect(() => {
          const id = setInterval(() => tick(), 1000);
          return () => clearInterval(id);
        }, [appActive]);
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/useTicker.ts", depsOnly).length,
      1,
    );

    // Commented-out guard must FAIL.
    const commentedGuard = `
      export function useTicker(appActive: boolean) {
        useEffect(() => {
          // if (!appActive) return;
          const id = setInterval(() => tick(), 1000);
          return () => clearInterval(id);
        }, [appActive]);
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/useTicker.ts", commentedGuard).length,
      1,
    );

    // Clearing a DIFFERENT timer in AppState listener must FAIL for the unpaused timer.
    const wrongTimerCleared = `
      export function useTicker() {
        useEffect(() => {
          let other: ReturnType<typeof setInterval> | null = null;
          const sub = AppState.addEventListener("change", () => {
            if (other !== null) clearInterval(other);
          });
          const unpaused = setInterval(() => tick(), 1000);
          return () => { sub.remove(); clearInterval(unpaused); };
        }, []);
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/useTicker.ts", wrongTimerCleared).length,
      1,
    );

    // Real AST foreground guard PASSES.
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

    // AppState listener clearing the exact timer variable PASSES.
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

    // Mutating real useOfflineSnapshotAge.ts in memory: removing appActive from deps, removing
    // clearInterval(timer), or reversing guard polarity must each fail independently.
    const offlineAgePath = "apps/mobile/src/features/connection/useOfflineSnapshotAge.ts";
    const offlineAgeSrc = NodeFS.readFileSync(NodePath.join(repoRoot, offlineAgePath), "utf8");
    assert.equal(analyzeMobileUnpausedIntervals(offlineAgePath, offlineAgeSrc).length, 0);
    assert.equal(
      analyzeMobileUnpausedIntervals(offlineAgePath, offlineAgeSrc.replace("[visible, appActive]", "[visible]")).length,
      1,
    );
    assert.equal(
      analyzeMobileUnpausedIntervals(offlineAgePath, offlineAgeSrc.replace("clearInterval(timer);", "")).length,
      1,
    );
    assert.equal(
      analyzeMobileUnpausedIntervals(
        offlineAgePath,
        offlineAgeSrc.replace("if (!visible || !appActive) return;", "if (appActive) return;"),
      ).length,
      1,
    );
    // Changing `||` to `&&` lets the interval run while visible and backgrounded -> MUST fail.
    assert.equal(
      analyzeMobileUnpausedIntervals(
        offlineAgePath,
        offlineAgeSrc.replace("if (!visible || !appActive) return;", "if (!visible && !appActive) return;"),
      ).length,
      1,
    );

    // One-time AppState.currentState snapshot inside useEffect(..., []) is NOT reactive and must fail.
    const oneTimeSnapshot = `
      export function useSnapshotTicker() {
        useEffect(() => {
          if (AppState.currentState !== "active") return;
          const timer = setInterval(() => tick(), 1000);
          return () => clearInterval(timer);
        }, []);
      }
    `;
    assert.equal(
      analyzeMobileUnpausedIntervals("apps/mobile/src/features/demo/useSnapshotTicker.ts", oneTimeSnapshot).length,
      1,
    );

    // Real use-terminal-session.ts passes unmodified, and moving stopTimer() from the
    // background/inactive branch into the active branch MUST fail.
    const termSessionPath = "apps/mobile/src/state/use-terminal-session.ts";
    const termSessionSrc = NodeFS.readFileSync(NodePath.join(repoRoot, termSessionPath), "utf8");
    assert.equal(analyzeMobileUnpausedIntervals(termSessionPath, termSessionSrc).length, 0);
    const activeOnlyStop = termSessionSrc
      .replace("        stopTimer();\n        wakeDetector.markBackground(Date.now());", "        wakeDetector.markBackground(Date.now());")
      .replace("        startTimer();", "        stopTimer();\n        startTimer();");
    assert.notEqual(activeOnlyStop, termSessionSrc);
    assert.equal(analyzeMobileUnpausedIntervals(termSessionPath, activeOnlyStop).length, 1);

    // Real useSubscriptionUsage.ts passes unmodified, and moving clearInterval(timer) past the
    // `AppState.currentState !== "active"` early return MUST fail.
    const subUsagePath = "apps/mobile/src/widgets/useSubscriptionUsage.ts";
    const subUsageSrc = NodeFS.readFileSync(NodePath.join(repoRoot, subUsagePath), "utf8");
    assert.equal(analyzeMobileUnpausedIntervals(subUsagePath, subUsageSrc).length, 0);
    const clearOnlyWhenActive = subUsageSrc
      .replace("      if (timer !== undefined) clearInterval(timer);\n", "")
      .replace("      update();", "      if (timer !== undefined) clearInterval(timer);\n      update();");
    assert.notEqual(clearOnlyWhenActive, subUsageSrc);
    assert.equal(analyzeMobileUnpausedIntervals(subUsagePath, clearOnlyWhenActive).length, 1);
  });
});

describe("perf-guards: site-keyed shrink-only allowlist and CLI protection", () => {
  test("fails on same-file site replacement (1 -> 1 swap), fails on stale site, refuses to raise, and --init refuses overwrite", () => {
    const repoA = makeVirtualRepo({
      "apps/mobile/src/state/a.ts": `import { Atom } from "effect/reactivity"; const familyA = Atom.family(() => Atom.make(0).pipe(Atom.keepAlive));`,
    });
    const measuredA = measurePerfGuards(repoA);
    const siteA = measuredA["mobile-unbounded-keepalive-atom"][0]?.site;
    assert.ok(siteA);

    const allowlist: PerfGuardAllowlist = {
      ...emptyAllowlist(),
      guards: {
        ...emptyAllowlist().guards,
        "mobile-unbounded-keepalive-atom": [
          { file: "apps/mobile/src/state/a.ts", site: siteA, reason: "baseline" },
        ],
      },
    };

    const passEval = evaluatePerfGuards(measuredA, allowlist, (f) => f === "apps/mobile/src/state/a.ts");
    assert.equal(passEval.every((e) => e.status === "pass"), true);

    // Same-file site replacement: fix familyA while adding familyB in the SAME file (count stays 1 -> 1).
    // Site-keyed allowlist MUST fail with 1 new violation AND 1 stale entry!
    const swappedRepo = makeVirtualRepo({
      "apps/mobile/src/state/a.ts": `import { Atom } from "effect/reactivity"; const familyB = Atom.family(() => Atom.make(1).pipe(Atom.keepAlive));`,
    });
    const swappedMeasured = measurePerfGuards(swappedRepo);
    const swappedEval = evaluatePerfGuards(swappedMeasured, allowlist, () => true);
    const swapGuard = swappedEval.find((e) => e.id === "mobile-unbounded-keepalive-atom");
    assert.equal(swapGuard?.status, "fail");
    assert.equal(swapGuard?.newViolations.length, 1);
    assert.equal(swapGuard?.staleEntries.length, 1);
    assert.throws(
      () => shrinkPerfGuardAllowlist(swappedMeasured, allowlist, () => true),
      /refusing to raise perf-guard allowlist/,
    );

    // Fixing familyA without adding a new one -> FAIL with stale entry, then --shrink succeeds.
    const fixedRepo = makeVirtualRepo({
      "apps/mobile/src/state/a.ts": `import { Atom } from "effect/reactivity"; const familyA = Atom.family(() => Atom.make(0));`,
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

    // Self-contained cross-function interval swap fixture (decoupled from the live allowlist):
    // replacing usePollA's interval with setTimeout while adding an unrelated usePollC with the
    // same `const timer = setInterval(...)` variable name must fail with 1 stale + 1 new violation.
    const crossFnFile = "apps/mobile/src/features/demo/CrossFnScreen.tsx";
    const crossFnBaseSrc = `
      export function usePollA() {
        useEffect(() => {
          const timer = setInterval(() => setNow(Date.now()), 1000);
          return () => clearInterval(timer);
        }, []);
      }
      export function usePollB() {
        useEffect(() => {
          const timer = setInterval(() => refreshList(), 5000);
          return () => clearInterval(timer);
        }, []);
      }
    `;
    const crossFnBaseMeasured = measurePerfGuards(makeVirtualRepo({ [crossFnFile]: crossFnBaseSrc }));
    assert.equal(crossFnBaseMeasured["mobile-unpaused-setinterval"].length, 2);
    const crossFnAllowlist: PerfGuardAllowlist = {
      ...emptyAllowlist(),
      guards: {
        ...emptyAllowlist().guards,
        "mobile-unpaused-setinterval": crossFnBaseMeasured["mobile-unpaused-setinterval"].map((f) => ({
          file: f.file,
          site: f.site,
          reason: "fixture baseline",
        })),
      },
    };
    const crossFnSwappedSrc =
      crossFnBaseSrc.replace(
        "const timer = setInterval(() => setNow(Date.now()), 1000);",
        "const timer = setTimeout(() => setNow(Date.now()), 1000);", // discipline-allow: test-fixed-sleep string literal fixture replacing setInterval in swap test
      ) +
      `\nexport function usePollC() { useEffect(() => { const timer = setInterval(() => {}, 1000); return () => clearInterval(timer); }, []); }\n`;
    const crossFnSwappedMeasured = measurePerfGuards(makeVirtualRepo({ [crossFnFile]: crossFnSwappedSrc }));
    const crossFnEval = evaluatePerfGuards(crossFnSwappedMeasured, crossFnAllowlist, () => true).find(
      (e) => e.id === "mobile-unpaused-setinterval",
    );
    assert.equal(crossFnEval?.status, "fail");
    assert.equal(crossFnEval?.newViolations.length, 1);
    assert.equal(crossFnEval?.staleEntries.length, 1);
    assert.throws(
      () => shrinkPerfGuardAllowlist(crossFnSwappedMeasured, crossFnAllowlist, () => true),
      /refusing to raise perf-guard allowlist/,
    );

    // Self-contained same-component sibling useEffect swap fixture: replacing one useEffect's
    // setInterval with setTimeout while adding an unrelated useEffect setInterval in the SAME hook
    // must fail with 1 stale + 1 new violation (no <Hook>>useEffect#1 collision).
    const sameHookFile = "apps/mobile/src/features/demo/useRosterFixture.ts";
    const sameHookBaseSrc = `
      export function useRosterFixture() {
        useEffect(() => {
          const id = setInterval(refreshRemote, 60_000);
          return () => clearInterval(id);
        }, []);
      }
    `;
    const sameHookBaseMeasured = measurePerfGuards(makeVirtualRepo({ [sameHookFile]: sameHookBaseSrc }));
    assert.equal(sameHookBaseMeasured["mobile-unpaused-setinterval"].length, 1);
    const sameHookAllowlist: PerfGuardAllowlist = {
      ...emptyAllowlist(),
      guards: {
        ...emptyAllowlist().guards,
        "mobile-unpaused-setinterval": sameHookBaseMeasured["mobile-unpaused-setinterval"].map((f) => ({
          file: f.file,
          site: f.site,
          reason: "fixture baseline",
        })),
      },
    };
    const sameHookSwappedSrc = `
      export function useRosterFixture() {
        useEffect(() => {
          const id = setInterval(pollHealth, 5_000);
          return () => clearInterval(id);
        }, []);
        useEffect(() => {
          const id = setTimeout(refreshRemote, 60_000); // discipline-allow: test-fixed-sleep string literal fixture replacing setInterval in sibling useEffect swap test
          return () => clearTimeout(id);
        }, []);
      }
    `;
    const sameHookSwappedMeasured = measurePerfGuards(makeVirtualRepo({ [sameHookFile]: sameHookSwappedSrc }));
    const sameHookEval = evaluatePerfGuards(sameHookSwappedMeasured, sameHookAllowlist, () => true).find(
      (e) => e.id === "mobile-unpaused-setinterval",
    );
    assert.equal(sameHookEval?.status, "fail");
    assert.equal(sameHookEval?.newViolations.length, 1);
    assert.equal(sameHookEval?.staleEntries.length, 1);
    assert.throws(
      () => shrinkPerfGuardAllowlist(sameHookSwappedMeasured, sameHookAllowlist, () => true),
      /refusing to raise perf-guard allowlist/,
    );

    // CLI --init refuses to overwrite an existing checked-in allowlist.
    const initResult = NodeChildProcess.spawnSync(
      process.execPath,
      ["scripts/check-perf-guards.ts", "--init"],
      { cwd: repoRoot, encoding: "utf8" },
    );
    assert.notEqual(initResult.status, 0);
    assert.match(initResult.stderr, /Refusing --init/);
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
        content: `export const extraWrap = (reader: any, d: any) => { const next = reader.pull; return next.pipe(Effect.raceFirst(d)); };`,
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
