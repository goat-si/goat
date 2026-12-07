import { ForgeError } from "../protocol.ts";
type Pr = { host: string; repository: string; number: number };
type Scope = Pr & { fingerprint: string; account: string | null; path: string };
type Response = { status: number; body: string; headers: Readonly<Record<string, string | undefined>>; truncated: boolean; invalidUtf8: boolean };
type Entry = { pr: string; response: Response; etag: string; bytes: number };
const prKey = (pr: Pr) => JSON.stringify([pr.host.toLowerCase(), pr.repository.toLowerCase(), pr.number]);

/** Process-local LRU: only pinned, complete REST responses may supply validators or bodies. */
export class ConditionalRestCache {
  private readonly entries = new Map<string, Entry>();
  private bytes = 0;
  private epoch = 0;
  private readonly maxEntries: number;
  private readonly maxBytes: number;
  constructor(maxEntries = 128, maxBytes = 4 * 1024 * 1024) { this.maxEntries = maxEntries; this.maxBytes = maxBytes; }
  invalidate(pr: Pr): void {
    this.epoch++;
    const key = prKey(pr);
    for (const [id, entry] of this.entries) if (entry.pr === key) this.remove(id);
  }
  private remove(id: string): void {
    const old = this.entries.get(id);
    if (old) { this.bytes -= old.bytes; this.entries.delete(id); }
  }
  begin(scope: Scope) {
    const id = JSON.stringify([scope.fingerprint, scope.account, scope.host.toLowerCase(), scope.repository.toLowerCase(), scope.number, scope.path]);
    const prior = this.entries.get(id), epoch = this.epoch;
    return { id, prior, epoch, scope, etag: prior?.etag };
  }
  fail(request: ReturnType<ConditionalRestCache["begin"]>): void {
    if (this.entries.get(request.id) === request.prior) this.remove(request.id);
  }
  finish(request: ReturnType<ConditionalRestCache["begin"]>, response: Response): Response {
    const { id, prior, epoch, scope } = request;
    if (response.status === 304) {
      if (!prior || this.epoch !== epoch || this.entries.get(id) !== prior) throw new ForgeError("transport");
      this.entries.delete(id); this.entries.set(id, prior);
      return prior.response;
    }
    if (this.epoch !== epoch) return response;
    this.remove(id);
    const etag = response.headers.etag?.trim();
    const owner = prKey(scope);
    const bytes = Buffer.byteLength(response.body) + Buffer.byteLength(etag ?? "") + Buffer.byteLength(id) + Buffer.byteLength(owner);
    if (response.status === 200 && !response.truncated && !response.invalidUtf8 && etag && etag.length <= 1024 && !/[\r\n]/u.test(etag) && bytes <= this.maxBytes && this.maxEntries > 0) {
      while (this.entries.size >= this.maxEntries || this.bytes + bytes > this.maxBytes) {
        const oldest = this.entries.keys().next().value;
        if (oldest === undefined) break;
        this.remove(oldest);
      }
      this.entries.set(id, { pr: owner, response: { ...response, headers: { etag } }, etag, bytes }); this.bytes += bytes;
    }
    return response;
  }
  async read(scope: Scope, send: (etag?: string) => Promise<Response>): Promise<Response> {
    const request = this.begin(scope);
    try { return this.finish(request, await send(request.etag)); }
    catch (error) { this.fail(request); throw error; }
  }
}
