// The demo host's links to artifacts (docs/design/artifacts-publish.md): artifact_share over the in-memory store of
// fakeArtifacts.ts. It finds home folder paths only, and its links open nothing.
import type { ArtifactRecord, ArtifactShareAction, ArtifactShareLink, ArtifactSharesValue } from "@goat2/contracts-rs";
import type { FakeArtifactAnswer } from "./fakeArtifacts.ts";

const HOME_PATH = /(?:\/Users|\/home)\/[^\s\/"'<>)]+/g;

export class FakeArtifactShares {
  private readonly links = new Map<string, readonly ArtifactShareLink[]>();
  private seq = 0;

  answer(record: ArtifactRecord, action: ArtifactShareAction, textOf: (version: number) => string | null, now: number): FakeArtifactAnswer {
    const held = () => (this.links.get(record.artifactId) ?? []).filter((link) => link.expiresAtMs > now);
    const value = (more: Partial<ArtifactSharesValue> = {}): FakeArtifactAnswer => ({ ok: true, value: { artifactShares: { shares: held(), reach: "this_machine", listening: true, ...more } } });
    if (action.op === "list") return value();
    if (action.op === "revoke") {
      this.links.set(record.artifactId, held().filter((link) => link.snapshotId !== action.snapshotId));
      return value();
    }
    const text = textOf(action.version);
    if (text === null) return { ok: false, code: "not_found", reason: "not_found", message: "No such version." };
    const findings = text.split("\n").flatMap((line, index) => (line.search(HOME_PATH) >= 0 ? [{ line: index + 1, kind: "local_path" as const }] : []));
    const reviewSha256 = (record.title.length + ":" + text.length).padEnd(64, "0");
    if (action.op === "review") return value({ review: { version: action.version, reviewSha256, findings, sharedTitle: record.title, ...(findings.length > 0 ? { sharedText: text.replace(HOME_PATH, "~") } : {}) } });
    if (action.reviewSha256 !== reviewSha256) return { ok: false, code: "conflict", reason: "redaction_review_required", message: "The artifact changed." };
    this.seq += 1;
    const snapshotId = "snap_demo" + String(this.seq);
    this.links.set(record.artifactId, [{ snapshotId, version: action.version, title: record.title, redactions: findings.length, createdAtMs: now, expiresAtMs: now + action.ttlMs, url: "http://127.0.0.1:0/share/artifact#g2s2.demo" + String(this.seq) }, ...held()]);
    return value({ created: snapshotId });
  }
}
