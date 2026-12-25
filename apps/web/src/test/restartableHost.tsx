// A desktop app whose host can stop and start again with a new token and port, over the real transport, client and
// account store. The thread log outlives each host process, as the real one does; what a process answers does not.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { vi } from "vitest";
import type { DesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

export type AccountAnswer = string | null | "refused" | "forbidden" | "starting" | "network-error" | "never";
const DOWN: DesktopHostEndpoint = { wsUrl: null, token: null, status: "pending" };

interface Socket { readyState: number; onopen?: () => void; onclose?: () => void; onmessage?: (event: { data: string }) => void }

export class RestartableHost {
  readonly world = demoWorld();
  /** Every send_input the host processes read, with the token of the process that read it. */
  readonly inputs: Array<{ token: string; clientRequestId: string; text: string }> = [];
  /** What /api/account/status says: an account id, null for signed out, or a failure. */
  account: AccountAnswer = "owner";
  /** What a started sign-in answers. */
  login: object | null = null;
  /** The process writes the next message to its log and dies before it answers. */
  dieAfterAccept = false;
  /** The process reads the next message and dies before it writes anything. */
  dropNext = false;
  /** Processes take attachment uploads. */
  uploads = false;
  /** The only token the running process takes; null: any. */
  private accepts: string | null = null;
  /** Tokens the process refused: at the account read ("account") and at the socket's ticket ("socket"). */
  readonly refusals: Array<{ at: "account" | "socket"; token: string }> = [];
  private endpoint: DesktopHostEndpoint = DOWN;
  private readonly listeners = new Set<(next: DesktopHostEndpoint) => void>();
  private readonly sockets = new Set<Socket>();
  private ports = 4100;

  constructor() {
    const host = this;
    vi.stubGlobal("WebSocket", class {
      static OPEN = 1;
      readyState = 0;
      onopen?: () => void;
      onclose?: () => void;
      onmessage?: (event: { data: string }) => void;
      private readonly fake: FakeHost;
      private readonly token = host.endpoint.token ?? "";
      private muted = false;
      constructor() {
        host.sockets.add(this);
        this.fake = new FakeHost(host.world, { connect: "never", startDelayMs: 60_000 });
        if (host.uploads) host.takeUploads(this.fake);
        this.fake.onFrame((frame: HostFrame) => { if (this.readyState === 1 && !this.muted) this.onmessage?.({ data: JSON.stringify(frame) }); });
        queueMicrotask(() => {
          if (this.readyState !== 0) return;
          this.readyState = 1;
          (this.fake as unknown as { setState(state: "open"): void }).setState("open");
          this.onopen?.();
        });
      }
      send(raw: string) {
        const frame = JSON.parse(raw) as ClientFrame | { type: "transport_negotiate" };
        if (frame.type === "transport_negotiate" || frame.type === "client_ping") return;
        if (frame.type !== "send_input") { this.fake.send(frame); return; }
        host.inputs.push({ token: this.token, clientRequestId: frame.clientRequestId, text: frame.text });
        if (host.dropNext) { host.dropNext = false; host.stop(); return; }
        const known = host.world.threads[frame.threadId]?.lines.some((line) => line.type === "input.accepted" && line.clientRequestId === frame.clientRequestId);
        // The host reads its thread log for the id (goat2-host-core accept.rs prior_input), so a restart forgets nothing.
        if (known) { this.onmessage?.({ data: JSON.stringify({ type: "command_result", reqId: frame.reqId, ok: true, value: { deduped: true } }) }); return; }
        this.muted = host.dieAfterAccept;
        this.fake.send(frame);
        if (host.dieAfterAccept) { host.dieAfterAccept = false; host.stop(); }
      }
      close() { this.readyState = 3; host.sockets.delete(this); }
    });
    const page = globalThis.fetch.bind(globalThis);
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input instanceof Request ? input.url : input);
      if (!url.startsWith("http://127.0.0.1:")) return page(input, init);
      if (!url.endsWith("/auth/ws-ticket")) return new Response(null, { status: 404 });
      return this.refuses("socket", init) ? new Response(null, { status: 401 }) : Response.json({ ticket: "fixture" });
    }));
    window.goat2Host = {
      wsUrl: null, token: null,
      getHostEndpoint: () => this.endpoint,
      onHostEndpointChanged: (listener) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; },
    };
  }

  accountAsked(): void {}

  private refuses(at: "account" | "socket", init?: RequestInit): boolean {
    const token = (new Headers(init?.headers).get("authorization") ?? "").replace("Bearer ", "");
    if (this.accepts === null || token === this.accepts) return false;
    this.refusals.push({ at, token });
    return true;
  }

  /** The demo host takes uploads on the page's own origin only. */
  private takeUploads(fake: FakeHost) {
    fake.enableComposerAttachments();
    vi.stubGlobal("XMLHttpRequest", class extends window.XMLHttpRequest {
      override open(method: string, url: string | URL) { super.open(method, String(url).replace(/^http:\/\/127\.0\.0\.1:\d+/, window.location.origin), true); }
    });
  }

  /** The account store's fetch. */
  readonly accountFetch: typeof fetch = async (_input, init) => {
    this.accountAsked();
    if (this.refuses("account", init)) return Response.json({ error: "unauthenticated" }, { status: 401 });
    if (init?.method === "POST" && this.login) return Response.json(this.login);
    const answer = this.account;
    if (answer === "never") return new Promise<Response>(() => {});
    if (answer === "network-error") throw new TypeError("Failed to fetch");
    if (answer === "starting") return Response.json({ error: "pen_unavailable", message: "Pen is starting" }, { status: 503 });
    if (answer === "refused") return Response.json({ error: "unauthenticated" }, { status: 401 });
    if (answer === "forbidden") return Response.json({ error: "permission_denied" }, { status: 403 });
    return Response.json(answer === null ? { authenticated: false } : { authenticated: true, account: { accountId: answer } });
  };

  private publish(next: DesktopHostEndpoint) {
    this.endpoint = next;
    for (const listener of [...this.listeners]) listener(next);
  }

  /** A new process: new port, new token. */
  start(): string {
    this.ports += 1;
    const token = `run-${this.ports}`;
    this.publish({ wsUrl: `ws://127.0.0.1:${this.ports}/ws`, token, status: "ready" });
    return token;
  }

  /**
   * A host run as a service starts again on its own port: it takes only its new token, and the app has not noticed yet.
   * Returns the moment the app does.
   */
  restartService(): () => void {
    const token = "service-" + (this.refusals.length + 1) + "-" + this.ports;
    this.accepts = token;
    this.dropSockets();
    return () => this.publish({ ...this.endpoint, token });
  }

  /** The same process refuses the token the app has, for good. */
  refuseToken() {
    this.accepts = "none";
    this.dropSockets();
  }

  acceptAgain() { this.accepts = null; }

  /** The app loses sight of the process for a moment and finds the same one again. */
  blink() {
    const endpoint = this.endpoint;
    this.publish(DOWN);
    return () => this.publish(endpoint);
  }

  private dropSockets() {
    for (const socket of [...this.sockets]) { this.sockets.delete(socket); socket.readyState = 3; socket.onclose?.(); }
  }

  stop() {
    this.dropSockets();
    this.publish(DOWN);
  }

  /** The texts in the thread's log, in order. */
  accepted(threadId: string): string[] {
    return (this.world.threads[threadId]?.lines ?? []).flatMap((line) => line.type === "input.accepted" && line.clientRequestId.length > 0 ? [line.text] : []);
  }
}

/** A renderer: fresh modules, so an app quit or update keeps only what is on disk. */
export async function renderer() {
  vi.resetModules();
  const [provider, account, drafts, identity, popouts, dock, pending] = await Promise.all([
    import("../host/HostProvider.tsx"), import("../auth/cloudAccountClient.ts"), import("../composer/composerDraftStore.ts"),
    import("../host/hostIdentity.ts"), import("../desktop/threadPopoutOutbox.ts"), import("../requests/useDock.tsx"),
    import("../host/OwnerPending.tsx"),
  ]);
  return { provider, account, drafts, identity, popouts, dock, pending };
}
export type Renderer = Awaited<ReturnType<typeof renderer>>;

/** One window on this renderer. */
export function openWindow(m: Renderer, host: RestartableHost, children: ReactNode, path = "/") {
  history.replaceState({}, "", path);
  m.account.__resetCloudAccountStoreForTests({ fetchImpl: host.accountFetch });
  const value = m.provider.createHostFromLocation()!;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => root.render(<m.provider.HostProvider value={value} offline={<p data-offline="" />}>{children}</m.provider.HostProvider>));
  return {
    container,
    client: () => value.localSession!.getSnapshot().client,
    /** Lets answers, frames and timers of the next `ms` happen. */
    pass: (ms = 400) => act(async () => { await vi.advanceTimersByTimeAsync(ms); }),
    /** The window goes: the page writes what it holds, as pagehide does. */
    close() {
      window.dispatchEvent(new Event("pagehide"));
      act(() => root.unmount());
      container.remove();
      value.localSession!.getSnapshot().client.close();
    },
  };
}

/** The thread every editor below is open on. */
export const EDITOR_THREAD = "t-copy";

/** One window with an editor on the thread's draft; the text field is what a person could type into. */
export async function openEditor(m: Renderer, host: RestartableHost, open: Array<{ close(): void }>, { path = "/", watch = true, children = null }: { path?: string; watch?: boolean; children?: ReactNode } = {}) {
  let key = "";
  function Editor() {
    const client = m.provider.useClient();
    m.provider.useThread(watch ? EDITOR_THREAD : null);
    key = m.drafts.composerDraftKeyForThread(EDITOR_THREAD);
    const draft = m.drafts.useComposerDraft(key);
    const waiting = m.provider.useHostSelector((s) => s.outbox);
    return <>
      <textarea value={draft.text} onChange={() => {}} data-scope={client.storageScope} />
      <ul>{waiting.map((entry) => <li key={entry.clientRequestId} data-status={entry.status}>{entry.text}</li>)}</ul>
    </>;
  }
  const view = openWindow(m, host, <><Editor />{children}</>, path);
  open.push(view);
  await view.pass();
  return {
    ...view,
    key: () => key,
    field: () => view.container.querySelector("textarea"),
    type: (text: string) => act(() => { m.drafts.setComposerDraftText(key, text); }),
    async send(text: string) {
      act(() => { view.client().sendMessage({ threadId: EDITOR_THREAD }, text, "followup"); });
      await view.pass(50);
    },
    waiting: () => [...view.container.querySelectorAll("li")].map((row) => [row.textContent, row.getAttribute("data-status")]),
    close() { open.splice(open.indexOf(view), 1); view.close(); },
  };
}
