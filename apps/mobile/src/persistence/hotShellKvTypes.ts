/**
 * The key-value store and SQLite handle shapes the hot shell store and its SQLite backend share. Kept apart from
 * both so neither imports the other (src/dependency-graph.test.ts forbids the cycle).
 */
export interface HotShellKvStore {
  readonly getStringSync: (key: string) => string | null;
  readonly setStringSync: (key: string, value: string) => void;
  readonly deleteKeySync: (key: string) => void;
  readonly clearAllSync: () => void;
  readonly getStringAsync?: (key: string) => Promise<string | null>;
  readonly setStringAsync?: (key: string, value: string) => Promise<void>;
  readonly deleteKeyAsync?: (key: string) => Promise<void>;
  readonly flushBatchSync?: (
    entries: ReadonlyArray<readonly [key: string, value: string | null]>,
  ) => void;
  readonly flushBatchAsync?: (
    entries: ReadonlyArray<readonly [key: string, value: string | null]>,
  ) => Promise<void>;
  /** Keeps the store under its byte budget, returns free pages and empties the WAL (SQLite only). */
  readonly trimSync?: (options?: HotShellTrimOptions) => HotShellTrimResult;
}

export interface HotShellTrimOptions {
  /** Default HOT_SHELL_KV_MAX_BYTES. */
  readonly maxBytes?: number;
  /**
   * Rebuild a file that predates incremental auto-vacuum once it holds enough free pages. One
   * VACUUM of this small file on the JS thread: ask for it on the way to the background.
   */
  readonly convertAutoVacuum?: boolean;
}

export interface HotShellTrimResult {
  readonly bytesBefore: number;
  readonly evictedKeys: ReadonlyArray<string>;
}

export interface SyncSqliteDatabaseLike {
  readonly execSync: (sql: string) => void;
  readonly getFirstSync: <T>(sql: string, ...params: ReadonlyArray<string | number>) => T | null;
  readonly getAllSync?: <T>(
    sql: string,
    ...params: ReadonlyArray<string | number>
  ) => ReadonlyArray<T>;
  readonly runSync: (sql: string, ...params: ReadonlyArray<string | number>) => unknown;
  readonly runAsync?: (sql: string, ...params: ReadonlyArray<string | number>) => Promise<unknown>;
  readonly closeSync?: () => void;
  readonly closeAsync?: () => Promise<void>;
  readonly withTransactionAsync?: (task: () => Promise<void>) => Promise<void>;
  readonly withExclusiveTransactionAsync?: (
    task: (transaction: {
      readonly runAsync: (sql: string, ...params: ReadonlyArray<string | number>) => Promise<unknown>;
    }) => Promise<void>,
  ) => Promise<void>;
}
