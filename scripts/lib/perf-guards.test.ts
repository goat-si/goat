import assert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  analyzePerfGuardsInFile,
  analyzeSortComparatorDateParse,
  analyzeSqliteGuards,
  analyzeSyncCallbackCardsScan,
  analyzeUniffiStrongListeners,
  analyzeWebWakes,
  evaluatePerfGuards,
  isPerfGuardCandidateFile,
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

    // A store that opens through the shared journal helper is an open site like any other.
    const throughHelper = `
      use goat2_host_kit::sqlite_journal::Journal;
      pub fn open_shared(conn: &Connection) -> Result<()> {
        let journal = Journal::prepare(&conn, "store")?;
        journal.apply(&conn, "NORMAL")?;
        Ok(())
      }
    `;
    const helperFindings = analyzeSqliteGuards("crates/goat2-store/src/db.rs", throughHelper);
    assert.deepEqual(
      helperFindings.map((f) => f.site.split("#")[1]),
      ["wal:open_shared:journal_size_limit", "wal:open_shared:auto_vacuum"],
    );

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
    const tsFindings = analyzeSqliteGuards("apps/desktop/src/persistence/db.ts", tsMixed);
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
    assert.equal(analyzeSqliteGuards("apps/desktop/src/persistence/cache.ts", compliantSql).length, 0);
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
    assert.equal(analyzeSortComparatorDateParse("packages/goat2-client/runtime/state/order.ts", bad).length, 3);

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
    assert.equal(analyzeSortComparatorDateParse("packages/goat2-client/runtime/state/order.ts", scoped).length, 0);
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
      analyzeUniffiStrongListeners("native/ios/Packages/GoatMobileKit/Sources/GoatPenCore/Bridge.swift", swiftBad).length,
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
      analyzeUniffiStrongListeners("native/ios/Packages/GoatMobileKit/Sources/GoatPenCore/Bridge.swift", swiftGood).length,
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
        "native/android/libs/goat-pen-core/src/main/ffi-java/Bridge.kt",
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
        "native/android/libs/goat-pen-core/src/main/ffi-java/Bridge.kt",
        ktGood,
      ).length,
      0,
    );
  });
});

describe("perf-guards: web wakes (web-raw-interval, whole-snapshot-subscription, stream-frame-card-walk)", () => {
  const guardsOf = (text: string, file = "apps/web/src/state/wake.tsx") => analyzeWebWakes(file, text).map((f) => f.guard);

  test("flags every form of setInterval outside visibleInterval.ts, in production web files only", () => {
    const text = "export const run = () => { setInterval(tick, 1); window.setInterval(tick, 1); visibleInterval(tick, 1); };";
    assert.deepEqual(guardsOf(text), ["web-raw-interval", "web-raw-interval"]);
    assert.deepEqual(guardsOf(text, "apps/web/src/lib/visibleInterval.ts"), []);
    assert.deepEqual(guardsOf(text, "apps/web/src/state/wake.test.tsx"), []);
    assert.deepEqual(guardsOf(text, "apps/desktop/src/wake.ts"), []);
  });

  test("flags a subscription whose value is the client snapshot, and no selected slice or other store", () => {
    assert.deepEqual(guardsOf("const s = useSyncExternalStore(client.subscribe, client.getSnapshot);"), ["whole-snapshot-subscription"]);
    assert.deepEqual(guardsOf("const s = useSyncExternalStore(sub, () => hostClient.getSnapshot());"), ["whole-snapshot-subscription"]);
    assert.deepEqual(guardsOf("const s = useSyncExternalStore(sub, client ? client.getSnapshot : readNull);"), ["whole-snapshot-subscription"]);
    for (const whole of [
      "useSyncExternalStore(client.subscribe, () => { return client.getSnapshot(); });",
      "useSyncExternalStore(client.subscribe, () => client.getSnapshot().state);",
      "useHostSelector((s) => s);",
      "useHostSelector((s) => s.state, Object.is);",
      "useHostSelector((s) => s.state).cards;",
      "useOptionalHostSelector(client, (s) => s.state, null);",
    ]) assert.deepEqual(guardsOf("const s = " + whole), ["whole-snapshot-subscription"], whole);
    assert.deepEqual(guardsOf("const s = useHostSelector((s) => s.state.cards);"), []);
    assert.deepEqual(guardsOf("const s = useHostSelector((s) => s.state, (a, b) => a.cards === b.cards);"), []);
    assert.deepEqual(guardsOf("const s = useSyncExternalStore(client.subscribe, () => client.getSnapshot().connection);"), []);
    assert.deepEqual(guardsOf("const s = useSyncExternalStore(webSessionsStore.subscribe, webSessionsStore.getSnapshot);"), []);
  });

  test("flags a card walk on the plain subscription through conditions, constants, useCallback and local helpers", () => {
    const walks = [
      "useHostSelector((s) => findThreadCard(s.state.cards, id)?.machine);",
      "useHostSelector((s) => Object.keys(s.state.cards).length);",
      "useHostSelector((s) => Object.entries(s.state.cards ?? {}).find(([, card]) => card.pinned)?.[0]);",
      "useOptionalHostSelector(client, (s) => machineForNode(s.state.cards, node), null);",
      "useSyncExternalStore(client ? client.subscribe : none, () => findThreadCard(client.getSnapshot().state.cards, id));",
      "const subscribe = client?.subscribe ?? none; const read = useCallback(() => keyMachine(cards, id), [id]); useSyncExternalStore(subscribe, read);",
      "const subscribe = useCallback((cb) => client.subscribe(cb), [client]); useSyncExternalStore(subscribe, () => { for (const key in cards) use(key); });",
      "const count = (cards) => { for (const key in cards) n += 1; return n; }; client.subscribe(() => count(client.getSnapshot().state.cards));",
    ];
    for (const walk of walks) assert.deepEqual(guardsOf("export function Row() { " + walk + " }"), ["stream-frame-card-walk"], walk);
    const compliant = [
      "useCardsSelector((s) => findThreadCard(s.state.cards, id)?.machine);",
      "useSyncExternalStore(client ? cardsSubscribeOf(client) : none, () => findThreadCard(client.getSnapshot().state.cards, id));",
      "useHostSelector((s) => s.state.cards[id]?.title);",
      "client.subscribe(() => { for (const view of views) use(view); });",
      "client.subscribe(() => { for (const card of pinnedCards) use(card); });",
      "useHostSelector((s) => Object.keys(s.state.threads).length);",
      "store.subscribe(() => findThreadCard(cards, id));",
    ];
    for (const fine of compliant) assert.deepEqual(guardsOf("export function Row() { " + fine + " }"), [], fine);
  });
});

describe("perf-guards: the UniFFI guard reads the native bridges", () => {
  test("lists GoatPenCore and goat-pen-core sources, and no other native file", () => {
    const listed = listPerfGuardRepoFiles(repoRoot).filter((file) => file.startsWith("native/"));
    assert.ok(listed.includes("native/ios/Packages/GoatMobileKit/Sources/GoatPenCore/GoatPenTransportBridge.swift"));
    assert.ok(listed.includes("native/android/libs/goat-pen-core/src/main/ffi-java/expo/modules/goatpenrs/core/GoatClientCoreBridge.kt"));
    assert.ok(listed.every((file) => /\/(?:GoatPenCore|goat-pen-core)\//u.test(file)), listed.join("\n"));
    assert.equal(isPerfGuardCandidateFile("native/goat-pen-rs/ios/tests/SmokeMain.swift"), false);
  });
});

describe("perf-guards: site-keyed shrink-only allowlist and CLI protection", () => {
  test("fails on same-file site replacement (1 -> 1 swap), fails on stale site, refuses to raise, and --init refuses overwrite", () => {
    const repoA = makeVirtualRepo({
      "apps/web/src/state/a.ts": `export const byA = (xs: Row[]) => xs.sort((a, b) => Date.parse(a.t) - Date.parse(b.t));`,
    });
    const measuredA = measurePerfGuards(repoA);
    const siteA = measuredA["sort-comparator-date-parse"][0]?.site;
    assert.ok(siteA);

    const allowlist: PerfGuardAllowlist = {
      ...emptyAllowlist(),
      guards: {
        ...emptyAllowlist().guards,
        "sort-comparator-date-parse": [
          { file: "apps/web/src/state/a.ts", site: siteA, reason: "baseline" },
        ],
      },
    };

    const passEval = evaluatePerfGuards(measuredA, allowlist, (f) => f === "apps/web/src/state/a.ts");
    assert.equal(passEval.every((e) => e.status === "pass"), true);

    // Same-file site replacement: fix byA while adding byB in the SAME file (count stays 1 -> 1).
    // Site-keyed allowlist MUST fail with 1 new violation AND 1 stale entry!
    const swappedRepo = makeVirtualRepo({
      "apps/web/src/state/a.ts": `export const byB = (xs: Row[]) => xs.sort((a, b) => Date.parse(a.t) - Date.parse(b.t));`,
    });
    const swappedMeasured = measurePerfGuards(swappedRepo);
    const swappedEval = evaluatePerfGuards(swappedMeasured, allowlist, () => true);
    const swapGuard = swappedEval.find((e) => e.id === "sort-comparator-date-parse");
    assert.equal(swapGuard?.status, "fail");
    assert.equal(swapGuard?.newViolations.length, 1);
    assert.equal(swapGuard?.staleEntries.length, 1);
    assert.throws(
      () => shrinkPerfGuardAllowlist(swappedMeasured, allowlist, () => true),
      /refusing to raise perf-guard allowlist/,
    );

    // Fixing byA without adding a new one -> FAIL with stale entry, then --shrink succeeds.
    const fixedRepo = makeVirtualRepo({
      "apps/web/src/state/a.ts": `export const byA = (xs: Row[]) => xs.sort((a, b) => a.at - b.at);`,
    });
    const fixedMeasured = measurePerfGuards(fixedRepo);
    const staleEval = evaluatePerfGuards(fixedMeasured, allowlist, () => true);
    const sortStale = staleEval.find((e) => e.id === "sort-comparator-date-parse");
    assert.equal(sortStale?.status, "fail");
    assert.equal(sortStale?.staleEntries.length, 1);
    assert.match(formatPerfGuardReport(staleEval, 5), /STALE/);

    const shrunk = shrinkPerfGuardAllowlist(fixedMeasured, allowlist, () => true);
    assert.equal(shrunk.guards["sort-comparator-date-parse"].length, 0);
    const afterShrink = evaluatePerfGuards(fixedMeasured, shrunk, () => true);
    assert.equal(afterShrink.every((e) => e.status === "pass"), true);

    // CLI --init refuses to overwrite an existing checked-in allowlist.
    const initResult = NodeChildProcess.spawnSync(
      process.execPath,
      ["scripts/check-perf-guards.ts", "--init"],
      { cwd: repoRoot, encoding: "utf8" },
    );
    assert.notEqual(initResult.status, 0);
    assert.match(initResult.stderr, /Refusing --init/);
  });

  test("mutation proof: every static guard fails on an injected regression against the live allowlist", () => {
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
        id: "sort-comparator-date-parse",
        file: "packages/goat2-client/runtime/state/syntheticSort.ts",
        content: `export const s = (xs: Array<{ t: string }>) => xs.sort((a, b) => Date.parse(a.t) - Date.parse(b.t));`,
      },
      {
        id: "sync-callback-cards-scan",
        file: "apps/web/src/state/syntheticSync.ts",
        content: `export const w = (c: { subscribe(fn: () => void): void }, cards: Record<string, unknown>) => c.subscribe(() => Object.values(cards));`,
      },
      {
        id: "uniffi-strong-self-listener",
        file: "native/ios/Packages/GoatMobileKit/Sources/GoatPenCore/SyntheticBridge.swift",
        content: `class B { func s() throws { _ = try engine.subscribe(listener: self) } }`,
      },
      {
        id: "web-raw-interval",
        file: "apps/web/src/state/syntheticPoll.ts",
        content: `export const poll = (tick: () => void) => setInterval(tick, 3000);`,
      },
      {
        id: "whole-snapshot-subscription",
        file: "apps/web/src/state/syntheticSnapshot.tsx",
        content: `export const useAll = (client: HostClient) => useSyncExternalStore(client.subscribe, client.getSnapshot);`,
      },
      {
        id: "stream-frame-card-walk",
        file: "apps/web/src/state/syntheticWalk.tsx",
        content: `export const useCard = (id: string) => useHostSelector((s) => findThreadCard(s.state.cards, id));`,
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
