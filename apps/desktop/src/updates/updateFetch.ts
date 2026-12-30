// The updater's only way to the network: Chromium's stack (Electron net), so an update goes through the proxy this computer
// uses, whether it comes from the environment (updateProxy.ts) or from the operating system, a PAC file included.
// It sends exactly one hop. ElectronUpdaterAdapter.fetchValidated checks every URL, follows redirects and sets the timeout.
import { Readable } from "node:stream";
import type { ClientRequest, ClientRequestConstructorOptions, FromPartitionOptions, IncomingMessage, Session } from "electron";
import {
  bareHost, resolveUpdateProxyRoute, UpdateProxyError,
  type UpdateProxyEnv, type UpdateProxyRoute,
} from "./updateProxy.ts";

export interface UpdateFetchInit {
  readonly method: "GET";
  readonly headers?: Readonly<Record<string, string>>;
  readonly cache?: RequestCache;
  /** A redirect is answered as it is, never followed. */
  readonly redirect: "manual";
  readonly signal: AbortSignal;
}
export type UpdateFetch = (url: string, init: UpdateFetchInit) => Promise<Response>;

export type UpdateSession = Pick<Session, "setProxy" | "forceReloadProxyConfig" | "resolveProxy" | "setSpellCheckerEnabled">;

export interface UpdateFetchDeps {
  readonly request: (options: ClientRequestConstructorOptions) => ClientRequest;
  readonly fromPartition: (partition: string, options: FromPartitionOptions) => UpdateSession;
  /** Read for every request: the login shell can add proxy variables after the app started. */
  readonly env: () => UpdateProxyEnv;
  /** Settles once `env` is worth reading. Must settle on its own. */
  readonly ready?: () => Promise<unknown>;
  readonly log?: (line: string) => void;
}

/** A request that failed in Chromium's network stack. */
class UpdateNetworkError extends Error {
  readonly code: string;

  constructor(code: string) {
    super(`net::${code}`);
    this.code = code;
  }
}

/** Failures only a proxy, or the setup of one, causes. */
const PROXY_CODES = /PROXY|_PROXIES|TUNNEL|SOCKS|PAC_/u;
/**
 * Failures to reach a server, which are the proxy's when the request went through one. A TLS failure is not: the tunnel
 * worked, and the proxy setting can be right.
 */
const REACH_CODES = /^ERR_(?:EMPTY_RESPONSE$|TIMED_OUT$|CONNECTION_|ADDRESS_|NAME_)/u;
/** How long a failed request waits to learn whether this computer's settings name a proxy. */
export const ROUTE_ANSWER_MS = 1_000;
/** How long a session's own proxy settings may take, whatever the caller's timeout. */
const SESSION_SETUP_MS = 10_000;
const NULL_BODY_STATUSES: ReadonlySet<number> = new Set([204, 205, 304]);

const ROUTE_LOG: Readonly<Record<UpdateProxyRoute["kind"], string>> = {
  direct: "update requests go direct (NO_PROXY or this computer)",
  system: "update requests use this computer's proxy settings",
  proxy: "update requests use the proxy from the environment",
  unusable: "the environment names a proxy that cannot be used",
};

function proxyError(code: string, route: UpdateProxyRoute): UpdateProxyError {
  return new UpdateProxyError(code, "variable" in route ? route.variable : null);
}

function toNetworkError(error: unknown): unknown {
  const code = error instanceof Error ? /^net::(ERR_[A-Z0-9_]+)$/u.exec(error.message)?.[1] : undefined;
  return code === undefined ? error : new UpdateNetworkError(code);
}

/** Chromium decodes a header as UTF-8, while Headers takes one character per byte, as Node's fetch hands them over. */
function headerText(value: string): string {
  return /[^\u0000-\u00ff]/u.test(value) ? Buffer.from(value, "utf8").toString("latin1") : value;
}

/** Settles like `work`, or rejects with the signal's reason as soon as it aborts. */
function untilAborted<T>(work: Promise<T>, signal: AbortSignal): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const abort = (): void => reject(signal.reason);
    if (signal.aborted) abort();
    else signal.addEventListener("abort", abort, { once: true });
    work.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });
}

/** Settles like `work`, or like `late()` once `ms` have passed. */
async function within<T>(work: Promise<T>, ms: number, late: () => T | Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<T>((resolve) => { timer = setTimeout(() => resolve(late()), ms); });
  return Promise.race([work, deadline]).finally(() => clearTimeout(timer));
}

/** Whether this computer's settings send `target` through a proxy. A PAC file that never arrives is a proxy problem too. */
async function systemUsesProxy(session: UpdateSession, target: string): Promise<boolean> {
  return (await within<string | null>(session.resolveProxy(target).catch(() => "DIRECT"), ROUTE_ANSWER_MS, () => null)) !== "DIRECT";
}

export function createUpdateFetch(deps: UpdateFetchDeps): UpdateFetch {
  // One session per route, apart from the app's own: window traffic keeps its proxy settings, cookies and cache, and a
  // session never changes its proxy while a request may be using it.
  const sessions = new Map<string, Promise<UpdateSession>>();
  let opened = 0;
  let loggedRoute: string | null = null;

  async function openSession(partition: string, route: UpdateProxyRoute, target: string): Promise<UpdateSession> {
    const server = route.kind === "proxy" ? route.server : null;
    const session = deps.fromPartition(partition, { cache: false });
    // It would download its dictionary through the proxy.
    session.setSpellCheckerEnabled(false);
    await session.setProxy(server === null ? { mode: "direct" } : {
      mode: "fixed_servers",
      proxyRules: server.rules,
      // updateProxy.ts has already decided what goes direct.
      proxyBypassRules: "<-loopback>",
    });
    // setProxy settles before the network service uses the new settings, and a request sent then would go direct.
    await session.forceReloadProxyConfig();
    if ((await session.resolveProxy(target)) !== (server?.resolved ?? "DIRECT")) throw proxyError("ERR_NO_SUPPORTED_PROXIES", route);
    return session;
  }

  function sessionFor(route: Exclude<UpdateProxyRoute, { kind: "unusable" }>, target: string): Promise<UpdateSession> {
    const key = route.kind === "proxy" ? route.server.rules : route.kind;
    let session = sessions.get(key);
    if (session === undefined) {
      const partition = `goat2-updates-${(opened += 1)}`;
      if (route.kind === "system") {
        // The settings of the operating system are a session's own default.
        const system = deps.fromPartition(partition, { cache: false });
        system.setSpellCheckerEnabled(false);
        session = Promise.resolve(system);
      } else {
        session = within(openSession(partition, route, target), SESSION_SETUP_MS, () => Promise.reject(new UpdateNetworkError("ERR_TIMED_OUT")));
      }
      const setup = session;
      sessions.set(key, session);
      // A setup that failed is tried again by the next request.
      setup.catch(() => { if (sessions.get(key) === setup) sessions.delete(key); });
    }
    return session;
  }

  /** The person's proxy is the problem: say that, instead of a network error they cannot place. */
  async function blameProxy(cause: unknown, route: UpdateProxyRoute, session: UpdateSession | null, target: string, signal: AbortSignal): Promise<unknown> {
    const error = toNetworkError(cause);
    if (error instanceof UpdateProxyError) return error;
    const timedOut = signal.aborted && (signal.reason as Error | undefined)?.name === "TimeoutError";
    const code = timedOut ? "ERR_TIMED_OUT" : error instanceof UpdateNetworkError ? error.code : null;
    if (code === null) return error;
    if (PROXY_CODES.test(code)) return proxyError(code, route);
    if (!REACH_CODES.test(code)) return error;
    const proxied = route.kind === "proxy" ||
      (route.kind === "system" && session !== null && (await systemUsesProxy(session, target)));
    return proxied ? proxyError(code, route) : error;
  }

  return async (url, init) => {
    init.signal.throwIfAborted();
    if (deps.ready !== undefined) await untilAborted(deps.ready(), init.signal);
    const route = resolveUpdateProxyRoute(new URL(url), deps.env());
    if (loggedRoute !== route.kind) {
      loggedRoute = route.kind;
      deps.log?.(`updates: ${ROUTE_LOG[route.kind]}`);
    }
    if (route.kind === "unusable") throw proxyError("ERR_NO_SUPPORTED_PROXIES", route);
    let session: UpdateSession | null = null;
    try {
      session = await untilAborted(sessionFor(route, url), init.signal);
      return await sendOnce(deps.request, session, url, route, init);
    } catch (error) {
      throw await blameProxy(error, route, session, url, init.signal);
    }
  };
}

function sendOnce(
  open: UpdateFetchDeps["request"],
  session: UpdateSession,
  url: string,
  route: UpdateProxyRoute,
  init: UpdateFetchInit,
): Promise<Response> {
  return new Promise<Response>((resolve, reject) => {
    const request = open({
      method: init.method,
      url,
      session: session as Session,
      redirect: "manual",
      // fetch also asks the caches on the way not to answer; net.request leaves that to its caller.
      headers: { ...(init.cache === "no-store" ? { "cache-control": "no-cache", pragma: "no-cache" } : {}), ...init.headers },
      ...(init.cache !== undefined ? { cache: init.cache } : {}),
    });
    const abort = (): void => {
      reject(init.signal.reason);
      request.abort();
    };
    const respond = (body: ReadableStream | null, status: number, headers: Headers): void => {
      const response = new Response(body, { status, headers });
      Object.defineProperty(response, "url", { value: url });
      resolve(response);
    };
    init.signal.addEventListener("abort", abort, { once: true });

    let signedIn = false;
    request.on("login", (asker, answer) => {
      const server = route.kind === "proxy" ? route.server : null;
      // Only the proxy these credentials belong to, and once: Chromium asks again for as long as they are refused.
      if (server?.credentials && !signedIn && asker.isProxy && bareHost(asker.host) === server.host && asker.port === server.port) {
        signedIn = true;
        answer(server.credentials.username, server.credentials.password);
      } else {
        answer();
      }
    });
    request.on("redirect", (status, _method, redirectUrl, responseHeaders) => {
      init.signal.removeEventListener("abort", abort);
      // The header as the server wrote it, so the caller judges the same text it always has. The request ends here.
      const written = responseHeaders["location"]?.[0];
      respond(null, status, new Headers({ location: written !== undefined && /^[\x20-\x7e]+$/u.test(written) ? written : redirectUrl }));
    });
    request.on("error", (error) => {
      init.signal.removeEventListener("abort", abort);
      reject(error);
    });
    request.on("response", (message) => {
      // From here on the body watches the signal itself.
      init.signal.removeEventListener("abort", abort);
      try {
        // A proxy that refuses the sign-in answers in the server's place, for https too.
        if (message.statusCode === 407 && route.kind !== "direct") throw proxyError("ERR_PROXY_AUTH_REQUESTED", route);
        const headers = new Headers();
        for (const [name, value] of Object.entries(message.headers)) headers.set(name, headerText(Array.isArray(value) ? value.join(", ") : value));
        const empty = NULL_BODY_STATUSES.has(message.statusCode);
        respond(empty ? null : bodyOf(message, request, init.signal), message.statusCode, headers);
        if (!empty) return;
      } catch (error) {
        reject(error);
      }
      request.abort();
    });
    request.end();
  });
}

/** The response's bytes as they are read. Cancelling them, or the signal, ends the request. */
function bodyOf(message: IncomingMessage, request: ClientRequest, signal: AbortSignal): ReadableStream {
  // Electron's IncomingMessage is a Readable whose reads hold Chromium's data pipe back.
  const readable = message as unknown as Readable;
  const abort = (): void => void readable.destroy(signal.reason as Error);
  signal.addEventListener("abort", abort, { once: true });
  readable.once("close", () => {
    signal.removeEventListener("abort", abort);
    if (!readable.readableEnded) request.abort();
  });
  return Readable.toWeb(readable) as ReadableStream;
}
