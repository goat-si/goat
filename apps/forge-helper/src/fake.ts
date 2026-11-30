import type { PullRequestSummary } from "@goat2/contracts-rs";

import {
  ForgeError, type ForgeDriver, type ForgeProviderRequest, type ForgeProviderStatus,
  type ForgeRequestContext, type PullRequestDetail, type PullRequestKey,
} from "./protocol.ts";

export interface FakeOptions {
  readonly pullRequests?: ReadonlyArray<PullRequestSummary>;
  readonly failures?: ReadonlyArray<"transport">;
  /** Test-only controls; these are not accepted in protocol seed data. */
  readonly delayMs?: number;
  readonly onCall?: (key: PullRequestKey) => void;
  readonly onCancel?: (key: PullRequestKey) => void;
}

function keyOf(key: Pick<PullRequestKey, "host" | "repository" | "number">): string {
  return JSON.stringify([key.host, key.repository, key.number]);
}

export class FakeForgeDriver implements ForgeDriver {
  private readonly records = new Map<string, PullRequestSummary>();
  private readonly failures: Array<"transport">;
  private readonly options: FakeOptions;
  private calls = 0;
  private cancellations = 0;

  constructor(options: FakeOptions = {}) {
    this.options = options;
    this.failures = [...(options.failures ?? [])];
    for (const record of options.pullRequests ?? []) this.setPullRequest(record);
  }

  get callCount(): number { return this.calls; }
  get cancelCount(): number { return this.cancellations; }

  setPullRequest(record: PullRequestSummary): void {
    this.records.set(keyOf(record), structuredClone(record));
  }

  queueFailure(failure: "transport"): void { this.failures.push(failure); }

  async getProviderStatus(_context: ForgeProviderRequest, _signal: AbortSignal): Promise<ReadonlyArray<ForgeProviderStatus>> {
    throw new ForgeError("unavailable");
  }

  async getPullRequestDetail(_key: PullRequestKey, _signal: AbortSignal, _context: ForgeRequestContext): Promise<PullRequestDetail> {
    throw new ForgeError("unavailable");
  }

  async getPullRequest(key: PullRequestKey, signal?: AbortSignal): Promise<PullRequestSummary> {
    this.calls += 1;
    this.options.onCall?.(key);
    if (signal?.aborted) {
      this.cancellations += 1;
      this.options.onCancel?.(key);
      throw new ForgeError("cancelled");
    }
    if ((this.options.delayMs ?? 0) > 0) {
      await new Promise<void>((resolve, reject) => {
        const abort = () => {
          clearTimeout(timer);
          this.cancellations += 1;
          this.options.onCancel?.(key);
          reject(new ForgeError("cancelled"));
        };
        const timer = setTimeout(() => { signal?.removeEventListener("abort", abort); resolve(); }, this.options.delayMs);
        signal?.addEventListener("abort", abort, { once: true });
      });
    }
    if (this.failures.shift() === "transport") throw new ForgeError("transport");
    const record = this.records.get(keyOf(key));
    if (record === undefined) throw new ForgeError("not_found");
    return structuredClone(record);
  }
}
