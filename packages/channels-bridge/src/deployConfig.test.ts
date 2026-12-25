import { describe, expect, it } from "vitest";
import { DEFAULT_ENTITLEMENT_AUDIENCE, DEFAULT_ENTITLEMENT_JWKS_URL } from "./types.ts";

// The package compiles with `types: []`, so Node built-ins are loaded untyped.
interface SqliteDb {
  exec(sql: string): void;
  prepare(sql: string): { all(): Array<{ type: string; name: string; sql: string }> };
  close(): void;
}
interface NodeFs {
  readFileSync(path: URL, encoding: "utf8"): string;
}

async function loadFs(): Promise<NodeFs> {
  return (await import("node:fs" as string)) as NodeFs;
}

async function openMemoryDb(): Promise<SqliteDb> {
  const sqlite = (await import("node:sqlite" as string)) as { DatabaseSync: new (path: string) => SqliteDb };
  return new sqlite.DatabaseSync(":memory:");
}

const MIGRATIONS = ["0001_init.sql", "0002_live_schema_repair.sql", "0003_pending_delivery_account.sql"];

async function schemaAfter(setupSql: readonly string[]): Promise<string[]> {
  const db = await openMemoryDb();
  try {
    for (const sql of setupSql) db.exec(sql);
    return db
      .prepare("SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY type, name")
      .all()
      .map((row) => `${row.type} ${row.name}: ${row.sql.replace(/--[^\n]*/g, "").replace(/\s+/g, " ").trim()}`);
  } finally {
    db.close();
  }
}

describe("deployed bridge configuration", () => {
  it("brings the live pre-0002 database to the same schema as a fresh database", async () => {
    const fs = await loadFs();
    const read = (name: string): string => fs.readFileSync(new URL(`../migrations/${name}`, import.meta.url), "utf8");
    const fresh = await schemaAfter(MIGRATIONS.map(read));
    const live = await schemaAfter([
      fs.readFileSync(new URL("./testing/live-schema-pre-0002.sql", import.meta.url), "utf8"),
      ...MIGRATIONS.slice(1).map(read),
    ]);
    expect(live).toEqual(fresh);
    expect(fresh.some((line) => line.startsWith("table active_host_sessions:") && line.includes("session_id TEXT PRIMARY KEY"))).toBe(true);
    expect(fresh.some((line) => line.startsWith("table telegram_bound_handoffs:"))).toBe(true);
    expect(fresh.some((line) => line.startsWith("table pending_webhook_deliveries:") && line.includes("account_id TEXT NOT NULL"))).toBe(true);
  });

  it("verifies the audience goat-cloud mints host entitlements for", async () => {
    const fs = await loadFs();
    const wrangler = fs.readFileSync(new URL("../wrangler.toml", import.meta.url), "utf8");
    const configured = /^ENTITLEMENT_AUDIENCE\s*=\s*"([^"]*)"/m.exec(wrangler)?.[1];
    // goat-cloud (auth.trygoat.ai) signs host entitlements with aud "goat2-pen-relay", the audience the
    // Pen relay checks too; any other value rejects every host with 401 audience_mismatch.
    expect(configured).toBe("goat2-pen-relay");
    expect(DEFAULT_ENTITLEMENT_AUDIENCE).toBe("goat2-pen-relay");
  });

  it("fetches goat-cloud's RFC 8037 JWKS, not the Go relay key list", async () => {
    const fs = await loadFs();
    const wrangler = fs.readFileSync(new URL("../wrangler.toml", import.meta.url), "utf8");
    const configured = /^ENTITLEMENT_JWKS_URL\s*=\s*"([^"]*)"/m.exec(wrangler)?.[1];
    // auth.trygoat.ai/v1/keys serves the Go relay's {kid, pub} list, which the JWK verifier cannot
    // read; /.well-known/jwks.json serves the same keys as OKP/Ed25519 JWKs.
    expect(configured).toBe("https://auth.trygoat.ai/.well-known/jwks.json");
    expect(DEFAULT_ENTITLEMENT_JWKS_URL).toBe("https://auth.trygoat.ai/.well-known/jwks.json");
  });

  it("refuses to drop active_host_sessions while any host session row exists", async () => {
    const fs = await loadFs();
    const db = await openMemoryDb();
    try {
      db.exec(fs.readFileSync(new URL("./testing/live-schema-pre-0002.sql", import.meta.url), "utf8"));
      db.exec(
        "INSERT INTO active_host_sessions (node_id, account_id, jti, connected_at, expires_at) VALUES ('node_1', 'acct_1', 'jti_1', 1, 2)",
      );
      const repair = fs.readFileSync(new URL("../migrations/0002_live_schema_repair.sql", import.meta.url), "utf8");
      // D1 applies a migration file as one transaction; mirror that here.
      expect(() => db.exec(`BEGIN; ${repair}\nCOMMIT;`)).toThrow(/CHECK constraint failed/);
      db.exec("ROLLBACK");
      const rows = db.prepare("SELECT type, name, sql FROM sqlite_master WHERE name = 'active_host_sessions'").all();
      expect(rows[0]?.sql).toContain("node_id TEXT PRIMARY KEY");
    } finally {
      db.close();
    }
  });
});
