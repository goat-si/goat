// GOAT 2 module (no GOAT 1 file): the per-PR bounded ETag validators GitHubPullRequestApi.revalidatedRestRead uses,
// moved from apps/forge-helper/src/drivers/github-conditional-cache.ts so the adapted GitHubPullRequestApi in packages/v1
// (scripts/v1-lift.d/forge_helper.txt) reaches it without importing the helper app. The helper's read() loop, which
// fails with its own ForgeError, stays in the helper on top of this class.
type Pr = { host: string; repository: string; number: number };
type Scope = Pr & { fingerprint: string; account: string | null; path: string };
type Response = { status: number; body: string; headers: Readonly<Record<string, string | undefined>>; truncated: boolean; invalidUtf8: boolean };
type Entry = { pr: string; response: Response; etag: string; bytes: number; version: number };
type PrFlight = { generation: number; pending: number };
type KeyFlight = { pending: number; published: number };
type Request = { id: string; owner: string; scope: Scope; etag: string | undefined; version: number; generation: number; prFlight: PrFlight; keyFlight: KeyFlight; released: boolean; uncached: boolean };
const prKey = (pr: Pr) => JSON.stringify([pr.host.toLowerCase(), pr.repository.toLowerCase(), pr.number]);

/** Process-local LRU. Flight records exist only while bounded helper requests are in progress. */
export class ConditionalRestCache {
  private readonly entries = new Map<string, Entry>();
  private readonly prs = new Map<string, PrFlight>();
  private readonly keys = new Map<string, KeyFlight>();
  private bytes = 0;
  private version = 0;
  private readonly maxEntries: number;
  private readonly maxBytes: number;
  constructor(maxEntries = 128, maxBytes = 4 * 1024 * 1024) { this.maxEntries = maxEntries; this.maxBytes = maxBytes; }
  invalidate(pr: Pr): void {
    const owner = prKey(pr), flight = this.prs.get(owner);
    if (flight) flight.generation++;
    for (const [id, entry] of this.entries) if (entry.pr === owner) this.remove(id);
  }
  private remove(id: string): void {
    const old = this.entries.get(id);
    if (old) { this.bytes -= old.bytes; this.entries.delete(id); }
  }
  begin(scope: Scope, unconditional = false): Request {
    const id = JSON.stringify([scope.fingerprint, scope.account, scope.host.toLowerCase(), scope.repository.toLowerCase(), scope.number, scope.path]);
    const owner = prKey(scope);
    const prFlight = this.prs.get(owner) ?? { generation: 0, pending: 0 };
    const keyFlight = this.keys.get(id) ?? { pending: 0, published: 0 };
    if ((!this.prs.has(owner) && this.prs.size >= 512) || (!this.keys.has(id) && this.keys.size >= 512)) {
      return { id, owner, scope, etag: undefined, version: ++this.version, generation: 0, prFlight, keyFlight, released: false, uncached: true };
    }
    this.prs.set(owner, prFlight); this.keys.set(id, keyFlight);
    prFlight.pending++; keyFlight.pending++;
    return { id, owner, scope, etag: unconditional ? undefined : this.entries.get(id)?.etag, version: ++this.version, generation: prFlight.generation, prFlight, keyFlight, released: false, uncached: false };
  }
  release(request: Request): void {
    if (request.released) return;
    request.released = true;
    if (request.uncached) return;
    if (--request.prFlight.pending === 0) this.prs.delete(request.owner);
    if (--request.keyFlight.pending === 0) this.keys.delete(request.id);
  }
  fail(request: Request): void {
    if (!request.released && !request.uncached && request.version >= request.keyFlight.published) {
      request.keyFlight.published = request.version;
      this.remove(request.id);
    }
    this.release(request);
  }
  finish(request: Request, response: Response): Response | null {
    try {
      const { id, owner, scope, prFlight, keyFlight, version } = request;
      if (request.uncached) return response.status === 304 ? null : response;
      if (response.status === 304) {
        const current = this.entries.get(id);
        if (request.generation !== prFlight.generation || request.etag === undefined || current?.etag !== request.etag) return null;
        keyFlight.published = Math.max(keyFlight.published, version);
        this.entries.delete(id); this.entries.set(id, current);
        return current.response;
      }
      if (request.generation !== prFlight.generation || version < keyFlight.published) return response;
      keyFlight.published = version;
      this.remove(id);
      const etag = response.headers.etag?.trim();
      const bytes = Buffer.byteLength(response.body) + Buffer.byteLength(etag ?? "") + Buffer.byteLength(id) + Buffer.byteLength(owner);
      if (response.status === 200 && !response.truncated && !response.invalidUtf8 && etag && etag.length <= 1024 && !/[\r\n]/u.test(etag) && bytes <= this.maxBytes && this.maxEntries > 0) {
        while (this.entries.size >= this.maxEntries || this.bytes + bytes > this.maxBytes) {
          const oldest = this.entries.keys().next().value;
          if (oldest === undefined) break;
          this.remove(oldest);
        }
        this.entries.set(id, { pr: owner, response: { ...response, headers: { etag } }, etag, bytes, version }); this.bytes += bytes;
      }
      return response;
    } finally { this.release(request); }
  }
}
export type { Scope as ConditionalRestScope, Response as ConditionalRestResponse };
