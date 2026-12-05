// Adapted from GitManager.ts:298-311,2420-2474 (v1 @ 916b5ccc1b2).
import { ForgeError, hasOnlyKeys, isObject, type PullRequestKey } from "./protocol.ts";

export type CheckoutSource = {
  number: number; title: string; url: string; baseBranch: string; headBranch: string;
  headSha?: string | null; headRepositoryNameWithOwner?: string | null; isCrossRepository?: boolean;
};

export function checkoutInfo(key: PullRequestKey, source: CheckoutSource, headRef: string) {
  if (source.number !== key.number) throw new ForgeError("transport");
  const headRepo = source.headRepositoryNameWithOwner ?? null;
  if (source.isCrossRepository === true && headRepo !== null && headRepo.toLowerCase() === key.repository.toLowerCase()) throw new ForgeError("transport");
  const cross = source.isCrossRepository === true || (headRepo !== null && headRepo.toLowerCase() !== key.repository.toLowerCase());
  return {
    number: source.number, title: source.title, url: source.url, baseBranch: source.baseBranch,
    headBranch: source.headBranch, headSha: source.headSha ?? null,
    headRepositoryNameWithOwner: cross ? headRepo : null, isCrossRepository: cross,
    headRef, headRepositoryCloneUrl: null,
  };
}

export type CheckoutInfo = ReturnType<typeof checkoutInfo>;

export function isCheckoutInfo(value: unknown): value is CheckoutInfo {
  if (!isObject(value) || !hasOnlyKeys(value, ["number", "title", "url", "baseBranch", "headBranch", "headSha", "headRepositoryNameWithOwner", "isCrossRepository", "headRef", "headRepositoryCloneUrl"])) return false;
  const nonempty = (v: unknown) => typeof v === "string" && v.length > 0 && v.trim() === v;
  const nullable = (v: unknown) => v === null || nonempty(v);
  return Number.isInteger(value.number) && (value.number as number) > 0 && (value.number as number) <= 0xffffffff && nonempty(value.title) && nonempty(value.url) && nonempty(value.baseBranch) && nonempty(value.headBranch) && nullable(value.headSha) && nullable(value.headRepositoryNameWithOwner) && typeof value.isCrossRepository === "boolean" && nonempty(value.headRef) && nullable(value.headRepositoryCloneUrl);
}
