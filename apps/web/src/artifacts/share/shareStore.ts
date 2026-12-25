// One artifact's links as the Share control shows them: read when the control appears, and changed by the dialog.
import type { ArtifactShareAction, ArtifactShareReview, ArtifactSharesValue } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { readArtifactText, shareArtifact, type ArtifactAnswer, type ArtifactRef } from "../api.ts";

export interface ShareView {
  /** The version the dialog is about: the reviewed one, whatever the viewer shows since. */
  readonly version: number | null;
  /** null until the host answered. */
  readonly shares: ArtifactSharesValue | null;
  /** What a link to the reviewed version would show, with that version's own text; null while it is checked. */
  readonly review: { readonly value: ArtifactShareReview; readonly source: string } | null;
  readonly busy: boolean;
  /** A refusal: its reason, and the host's words when it has some. */
  readonly problem: { readonly reason: string | null; readonly message: string } | null;
}

export class ArtifactShareStore {
  private view: ShareView = { version: null, shares: null, review: null, busy: false, problem: null };
  private readonly listeners = new Set<() => void>();
  private asked = false;
  private reviews = 0;

  private readonly client: HostClient;
  private readonly artifact: ArtifactRef;
  constructor(client: HostClient, artifact: ArtifactRef) {
    this.client = client;
    this.artifact = artifact;
  }

  readonly getSnapshot = (): ShareView => this.view;
  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    if (!this.asked) {
      this.asked = true;
      void this.send({ op: "list" }).then((answer) => { if (answer.ok) this.set({ shares: answer.value }); });
    }
    return () => { this.listeners.delete(listener); };
  };

  private set(next: Partial<ShareView>): void {
    this.view = { ...this.view, ...next };
    for (const listener of this.listeners) listener();
  }

  private send(action: ArtifactShareAction): Promise<ArtifactAnswer<ArtifactSharesValue>> {
    return shareArtifact(this.client, this.artifact.artifactId, action);
  }

  /** Reads what a link to `version` would show. */
  async review(version: number, problem: ShareView["problem"] = null): Promise<void> {
    const mine = ++this.reviews;
    this.set({ version, review: null, problem });
    const [answer, source] = await Promise.all([this.send({ op: "review", version }), readArtifactText(this.client, this.artifact, version)]);
    if (mine !== this.reviews) return;
    if (!answer.ok) { this.set({ problem: answer }); return; }
    if (!source.ok) { this.set({ problem: source }); return; }
    const value = answer.value.review;
    this.set({ shares: answer.value, review: value ? { value, source: source.value.text } : null });
  }

  /** Makes a link to the reviewed copy; answers its id and address, or null when the host refused. */
  async create(ttlMs: number): Promise<{ readonly snapshotId: string; readonly url: string } | null> {
    const reviewed = this.view.review?.value;
    if (!reviewed || this.view.busy) return null;
    const answer = await this.change({ op: "create", version: reviewed.version, reviewSha256: reviewed.reviewSha256, ttlMs });
    if (answer.ok) return answer.value.shares.find((share) => share.snapshotId === answer.value.created) ?? null;
    if (answer.reason === "redaction_review_required") void this.review(reviewed.version, answer);
    return null;
  }

  /** Ends a link; answers whether it ended. */
  async end(snapshotId: string): Promise<boolean> {
    return (await this.change({ op: "revoke", snapshotId })).ok;
  }

  private async change(action: ArtifactShareAction): Promise<ArtifactAnswer<ArtifactSharesValue>> {
    this.set({ busy: true, problem: null });
    const answer = await this.send(action);
    this.set({ busy: false, ...(answer.ok ? { shares: answer.value } : { problem: answer }) });
    return answer;
  }
}
