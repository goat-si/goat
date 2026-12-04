// A private cursor lets a provider page be replayed in complete file slices under the frame cap.
import { createHash } from "node:crypto";
import { ForgeError, isObject, MAX_FRAME_LENGTH } from "./protocol.ts";
import type { PullRequestDiffResult } from "@goat2/contracts-rs";
const prefix = "goat2-diff-v1:";
const digest = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex");
type Resume = { scope: string; source: string | null; offset: number; page: string };
const scope = (input: Record<string, unknown>) => digest([input.cwd, input.host, input.repository, input.number, input.commit ?? null, input.path ?? null, isObject(input.revision) ? [input.revision.baseSha, input.revision.headSha] : null,
  isObject(input.credential) ? [input.credential.provider, input.credential.origin, input.credential.account, input.credential.sourceFingerprint, input.credential.credentialId ?? null, input.credential.generation ?? null, input.credential.secretKind ?? null, input.credential.source ?? null] : null]);
export function resumeCursor(input: Record<string, unknown>): Resume | undefined {
  if (typeof input.cursor !== "string" || !input.cursor.startsWith(prefix)) return undefined;
  try {
    const value: unknown = JSON.parse(Buffer.from(input.cursor.slice(prefix.length), "base64url").toString("utf8"));
    if (!isObject(value) || Object.keys(value).sort().join(",") !== "offset,page,scope,source" || value.scope !== scope(input) ||
      !(value.source === null || typeof value.source === "string") || typeof value.offset !== "number" || !Number.isSafeInteger(value.offset) || value.offset < 1 ||
      typeof value.page !== "string" || !/^[0-9a-f]{64}$/u.test(value.page)) throw new Error();
    return value as Resume;
  } catch { throw new ForgeError("bad_request"); }
}
export function frameDiff(input: Record<string, unknown>, result: PullRequestDiffResult, id: number, extra: object): PullRequestDiffResult {
  const resume = resumeCursor(input);
  const page = digest(result);
  if (resume && resume.page !== page) throw new ForgeError("transport");
  const starts = [...result.patch.matchAll(/(?:^|\n)diff --git /gu)].map((match) => (match.index ?? 0) + (match[0].startsWith("\n") ? 1 : 0));
  if (starts.length === 0 || starts[0] !== 0) {
    if (resume) throw new ForgeError("transport");
    if (Buffer.byteLength(JSON.stringify({ id, result, ...extra })) <= MAX_FRAME_LENGTH) return result;
    throw new ForgeError("payload_too_large");
  }
  const offset = resume?.offset ?? 0;
  if (offset >= starts.length) throw new ForgeError("transport");
  const source = resume ? resume.source : (typeof input.cursor === "string" ? input.cursor : null);
  const fit = (value: PullRequestDiffResult) => Buffer.byteLength(JSON.stringify({ id, result: value, ...extra })) <= MAX_FRAME_LENGTH;
  let best: PullRequestDiffResult | undefined;
  for (let end = offset + 1; end <= starts.length; end++) {
    const last = end === starts.length;
    const nextCursor = last ? result.nextCursor : prefix + Buffer.from(JSON.stringify({ scope: scope(input), source, offset: end, page })).toString("base64url");
    const { omittedFileStats, ...rest } = result;
    const candidate = { ...rest, patch: result.patch.slice(starts[offset], last ? undefined : starts[end]), nextCursor,
      ...(offset === 0 && omittedFileStats !== undefined ? { omittedFileStats } : {}) };
    if (!fit(candidate)) break;
    best = candidate;
  }
  if (!best) throw new ForgeError("payload_too_large");
  return best;
}
