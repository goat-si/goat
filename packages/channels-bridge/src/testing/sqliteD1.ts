import type { D1Database, D1PreparedStatement, D1Result } from "../types.ts";

// The package compiles with `types: []`, so Node built-ins are loaded untyped.
interface SqliteStatement {
  all(...params: readonly unknown[]): Record<string, unknown>[];
}
interface SqliteDb {
  exec(sql: string): void;
  prepare(sql: string): SqliteStatement;
}
interface NodeFs {
  readdirSync(path: URL): string[];
  readFileSync(path: URL, encoding: "utf8"): string;
}

/** D1 over a real in-memory SQLite database with every migration applied, for tests whose result depends on the SQL. */
export class SqliteD1Database implements D1Database {
  readonly sqlite: SqliteDb;
  /** Runs once, just before the next batch() or run() whose SQL matches: another request lands in between. */
  interleave: { readonly before: (sql: string) => boolean; readonly run: () => Promise<void> } | undefined;

  private constructor(sqlite: SqliteDb) {
    this.sqlite = sqlite;
  }

  static async open(): Promise<SqliteD1Database> {
    const { DatabaseSync } = (await import("node:sqlite" as string)) as {
      DatabaseSync: new (path: string) => SqliteDb;
    };
    const fs = (await import("node:fs" as string)) as NodeFs;
    const dir = new URL("../../migrations/", import.meta.url);
    const sqlite = new DatabaseSync(":memory:");
    for (const name of fs.readdirSync(dir).filter((file) => file.endsWith(".sql")).sort()) {
      sqlite.exec(fs.readFileSync(new URL(name, dir), "utf8"));
    }
    return new SqliteD1Database(sqlite);
  }

  prepare(query: string): D1PreparedStatement {
    return new SqliteD1Statement(this, query, []);
  }

  async batch<T = Record<string, unknown>>(
    statements: readonly D1PreparedStatement[],
  ): Promise<readonly D1Result<T>[]> {
    const own = statements as readonly SqliteD1Statement[];
    await this.runInterleaved(own.map((stmt) => stmt.query).join(";"));
    this.sqlite.exec("BEGIN IMMEDIATE");
    try {
      const results = own.map((stmt) => stmt.execute<T>());
      this.sqlite.exec("COMMIT");
      return results;
    } catch (err) {
      this.sqlite.exec("ROLLBACK");
      throw err;
    }
  }

  async runInterleaved(sql: string): Promise<void> {
    const hook = this.interleave;
    if (hook !== undefined && hook.before(sql)) {
      this.interleave = undefined;
      await hook.run();
    }
  }

  rows(table: string): Record<string, unknown>[] {
    return this.sqlite.prepare(`SELECT * FROM ${table}`).all();
  }

  /** Every table that holds `needle` in any column. */
  tablesContaining(needle: string): string[] {
    return this.sqlite
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
      .all()
      .map((row) => String(row["name"]))
      .filter((table) => JSON.stringify(this.rows(table)).includes(needle));
  }
}

class SqliteD1Statement implements D1PreparedStatement {
  private readonly db: SqliteD1Database;
  readonly query: string;
  private readonly params: readonly unknown[];

  constructor(db: SqliteD1Database, query: string, params: readonly unknown[]) {
    this.db = db;
    this.query = query;
    this.params = params;
  }

  bind(...values: readonly unknown[]): D1PreparedStatement {
    return new SqliteD1Statement(this.db, this.query, values);
  }

  execute<T>(): D1Result<T> {
    const results = this.db.sqlite.prepare(this.query).all(...this.params) as T[];
    const changes = Number(this.db.sqlite.prepare("SELECT changes() AS n").all()[0]?.["n"] ?? 0);
    return { results, success: true, meta: { changes } };
  }

  async first<T = Record<string, unknown>>(colName?: string): Promise<T | null> {
    const row = this.execute<Record<string, unknown>>().results[0];
    if (row === undefined) return null;
    return (colName !== undefined ? row[colName] : row) as T;
  }

  async run(): Promise<D1Result<Record<string, unknown>>> {
    await this.db.runInterleaved(this.query);
    return this.execute();
  }

  async all<T = Record<string, unknown>>(): Promise<D1Result<T>> {
    return this.execute<T>();
  }
}
