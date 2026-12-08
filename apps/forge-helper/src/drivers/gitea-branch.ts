// Branch lookup for Gitea and Forgejo pull requests.
//
// Adapted from Orca (github.com/stablyai/orca) at 1ff2ea4ccf43f98b46b00b5da7a50f66c0c9da1e:
// src/main/gitea/client.ts:91-108,196-246 (head filter, then a bounded unfiltered scan) and
// src/main/gitea/pull-request-head-ownership.ts:16-37 (branch match, fork rejection).
// MIT License, Copyright (c) 2026 Lovecast Inc.
//
// GOAT 2 changes: every page is read through the helper's admitted Forgejo API call (one snapshot,
// same host), rows are decoded with the pinned v1 schema, and only pull requests whose head lives in
// the base repository are returned, because a host-side discovery cannot tell which fork the user
// pushes to.
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import { decodeJsonResult } from "@goat/shared/schemaJson";

import { ForgejoPullRequest } from "../../../../packages/v1/source-control-forgejo/src/server/forgejoPullRequestJson.ts";
import { ForgeError } from "../protocol.ts";

export type GiteaPull = typeof ForgejoPullRequest.Type;

/** One admitted GET: the raw body and the response's `link` header, if any. */
export type GiteaGet = (path: string) => Promise<{ readonly body: string; readonly link: string | undefined }>;

/** Orca's bounds (client.ts:28-29): 50 rows per page, at most 5 pages per scan. */
export const GITEA_PAGE_LIMIT = 50;
export const GITEA_MAX_PAGES = 5;
const HEAD_QUERY = /^head:(\S{1,195})$/;

/** The branch named by a `head:<branch>` list query, or undefined for any other query. */
export function headQueryBranch(query: string | undefined): string | undefined {
  const branch = query === undefined ? undefined : HEAD_QUERY.exec(query)?.[1];
  if (branch === undefined) return undefined;
  if (branch.startsWith("-") || branch.includes("..") || /[\p{Cc}~^:?*[\\]/u.test(branch)) throw new ForgeError("bad_request");
  return branch;
}

/** Orca matchesBranch: the head ref, or the label a deleted head keeps (`branch` or `owner:branch`). */
export function matchesBranch(pull: GiteaPull, branch: string): boolean {
  if (pull.head.ref === branch) return true;
  const label = pull.head.label?.trim();
  return label === branch || label?.endsWith(`:${branch}`) === true;
}

/** Head and base in the requested repository. A deleted fork (null head repo) never qualifies. */
export function headInRepository(pull: GiteaPull, repository: string): boolean {
  const want = repository.toLowerCase();
  const head = pull.head.repo?.full_name.toLowerCase();
  const base = pull.base.repo?.full_name.toLowerCase();
  return head === want && (base === undefined || base === want) && pull.flow !== 1;
}

const decodePage = decodeJsonResult(Schema.NullOr(Schema.Array(ForgejoPullRequest)));

async function readPage(get: GiteaGet, path: string): Promise<{ rows: ReadonlyArray<GiteaPull>; more: boolean }> {
  const { body, link } = await get(path);
  const decoded = decodePage(body);
  if (Result.isFailure(decoded)) throw new ForgeError("transport");
  const rows = decoded.success ?? [];
  // Gitea and Forgejo name the next page in `link`; without the header only a full page can continue.
  return { rows, more: rows.length > 0 && (link === undefined ? rows.length >= GITEA_PAGE_LIMIT : /rel="?next"?/i.test(link)) };
}

/**
 * Open pull requests from `branch` into `repository`, newest update first. `truncated` means the
 * bounded scan stopped before the last page, so an empty answer is not proof that none exists.
 */
export async function findBranchPullRequests(
  get: GiteaGet,
  repository: string,
  branch: string,
): Promise<{ pulls: GiteaPull[]; truncated: boolean }> {
  const parts = repository.split("/");
  if (parts.length !== 2 || parts.some((part) => !part || part === "." || part === "..")) throw new ForgeError("bad_request");
  const base = `repos/${parts.map(encodeURIComponent).join("/")}/pulls?state=open&sort=recentupdate&limit=${GITEA_PAGE_LIMIT}`;
  const seen = new Map<number, GiteaPull>();
  const keep = (rows: ReadonlyArray<GiteaPull>) => {
    for (const row of rows) if (!seen.has(row.number) && matchesBranch(row, branch)) seen.set(row.number, row);
  };
  const result = (truncated: boolean) => ({
    pulls: [...seen.values()].filter((pull) => pull.state === "open" && !pull.merged && headInRepository(pull, repository)),
    truncated,
  });
  // Servers without the filter ignore `head` (Orca client.ts:103); then every row must be scanned.
  let filtered = true;
  for (let page = 1; page <= GITEA_MAX_PAGES; page++) {
    const { rows, more } = await readPage(get, `${base}&head=${encodeURIComponent(branch)}&page=${page}`);
    if (rows.some((row) => !matchesBranch(row, branch))) { filtered = false; break; }
    keep(rows);
    if (!more) return result(false);
  }
  if (filtered) return result(true);
  seen.clear();
  for (let page = 1; page <= GITEA_MAX_PAGES; page++) {
    const { rows, more } = await readPage(get, `${base}&page=${page}`);
    keep(rows);
    if (!more) return result(false);
  }
  return result(true);
}
