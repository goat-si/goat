// Repository-parent behavior adapted from Orca's repo-slug-upstream.ts:69-95 (MIT,
// Copyright (c) 2026 Lovecast Inc.); this uses GOAT's credential-scoped REST transport.
import { ForgeError } from "../protocol.ts";

type Response = { status: number; body: string; truncated?: boolean; invalidUtf8?: boolean };
type RecordValue = Record<string, unknown>;
const object = (value: unknown): RecordValue | null => value && typeof value === "object" && !Array.isArray(value) ? value as RecordValue : null;
const part = (value: unknown): value is string => typeof value === "string" && value.length <= 100 && /^[A-Za-z0-9_.-]+$/u.test(value) && value !== "." && value !== "..";
export const repositoryParts = (value: string): string[] | null => {
  const parts = value.split("/");
  return parts.length === 2 && parts.every(part) ? parts : null;
};

/** A null parent means a confirmed non-fork; incomplete evidence is an error. */
export async function readRepositoryParent(input: { host: string; repository: string; rest: (path: string) => Promise<Response> }): Promise<{ repository: string; parent: string | null }> {
  const parts = repositoryParts(input.repository);
  if (!parts || !input.host) throw new ForgeError("bad_request");
  const answer = await input.rest(`repos/${parts.map(encodeURIComponent).join("/")}`);
  if (answer.status !== 200 || answer.truncated || answer.invalidUtf8 || answer.body.length > 2_000_000) throw new ForgeError("transport");
  let row: RecordValue | null;
  try { row = object(JSON.parse(answer.body)); } catch { throw new ForgeError("transport"); }
  if (!row || typeof row.full_name !== "string" || row.full_name.toLowerCase() !== input.repository.toLowerCase() || typeof row.fork !== "boolean") throw new ForgeError("transport");
  if (!row.fork) return { repository: input.repository, parent: null };
  const parent = object(row.parent), owner = object(parent?.owner);
  if (!parent || !part(parent.name) || !part(owner?.login) || typeof parent.full_name !== "string" || parent.full_name.toLowerCase() !== `${owner.login}/${parent.name}`.toLowerCase() || !repositoryParts(parent.full_name) || parent.full_name.toLowerCase() === input.repository.toLowerCase()) throw new ForgeError("transport");
  return { repository: input.repository, parent: parent.full_name };
}

export function isRepositoryParent(value: unknown, expected: string): value is { repository: string; parent: string | null } {
  const row = object(value);
  return !!row && Object.keys(row).length === 2 && typeof row.repository === "string" &&
    row.repository.toLowerCase() === expected.toLowerCase() &&
    (row.parent === null || (typeof row.parent === "string" && repositoryParts(row.parent) !== null && row.parent.toLowerCase() !== expected.toLowerCase()));
}
