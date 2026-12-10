// Scenario shape for the GitHub contract recorder (record.ts).
import type { SourceControlProcessInput, SourceControlProcessOutput } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import type { VcsError } from "../../../../packages/v1/contracts/src/vcs.ts";
import type * as Effect from "effect/Effect";

/** One upstream request the helper sent. `path` is path and query; `url` is absolute. */
export interface Incoming {
  readonly method: string;
  readonly url: string;
  readonly path: string;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: unknown;
  /** GraphQL query text ("" for REST). */
  readonly query: string;
  readonly variables: Record<string, unknown> | undefined;
  /** 0-based position among this scenario's requests. */
  readonly index: number;
}

/** A scripted answer: JSON (object/array) or raw text body. `close` drops the connection. */
export type Reply = { readonly status?: number; readonly headers?: Readonly<Record<string, string>>; readonly body?: unknown } | "close";

export interface Scenario {
  /** Fixture path under crates/goat2-host-forge/tests/fixtures/forge-contract/github/. */
  readonly file: string;
  readonly name: string;
  /** Helper RPC method, for example "pr.get". */
  readonly method: string;
  /** RPC params without `credential` (the recorder adds a fixed GitHub snapshot). */
  readonly params: Record<string, unknown>;
  /** Credential host/account; defaults to the params host and "octocat". */
  readonly credential?: { readonly host?: string; readonly account?: string };
  /** Freeze Date.now (ISO time) so time-derived answers are stable. */
  readonly now?: string;
  /** Output of `gh --version` for forge.providers. */
  readonly ghVersion?: string;
  readonly answer: (request: Incoming) => Reply;
  /** Answers for direct fetch() calls (check-log location/storage); answer on the API origin. */
  readonly fetch?: (request: Incoming) => Reply;
  /** Optional real-process runner for a scenario exercising git. */
  readonly process?: (input: SourceControlProcessInput, run: (input: SourceControlProcessInput) => Effect.Effect<SourceControlProcessOutput, VcsError>) => Effect.Effect<SourceControlProcessOutput, VcsError>;
}

type Path = ReadonlyArray<string | number>;
type Indexable = Record<string | number, unknown>;

/** The JSON at `path` inside a scenario payload. */
export function at(value: unknown, path: Path): unknown {
  let node = value;
  for (const key of path) node = (node as Indexable)[key];
  return node;
}

/** A deep copy of a scenario payload with the JSON at each path replaced, in order. */
export function patched<T>(value: T, ...edits: ReadonlyArray<readonly [Path, unknown]>): T {
  const copy: unknown = structuredClone(value);
  for (const [path, next] of edits) {
    const parent = at(copy, path.slice(0, -1)) as Indexable;
    const last = path[path.length - 1];
    if (last === undefined) throw new Error("patched: empty path");
    parent[last] = next;
  }
  return copy as T;
}
