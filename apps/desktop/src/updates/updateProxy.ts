// Which way an update request goes: the proxy of the environment (HTTPS_PROXY, HTTP_PROXY, ALL_PROXY, NO_PROXY in any
// case), or else whatever the operating system is set to. updateFetch.ts sends the request that way.
import { BlockList, isIP } from "node:net";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { isLoopbackHost } from "./updateIntegrity.ts";

export type UpdateProxyEnv = Readonly<Record<string, string | undefined>>;

export interface UpdateProxyServer {
  /** For Session.setProxy: scheme, host and port. Never the credentials. */
  readonly rules: string;
  /** What Session.resolveProxy answers once the rules are in use. */
  readonly resolved: string;
  readonly host: string;
  readonly port: number;
  readonly credentials: { readonly username: string; readonly password: string } | null;
}

export type UpdateProxyRoute =
  | { readonly kind: "direct" }
  | { readonly kind: "system" }
  /** `variable` is the name of the environment variable, for the person who has to correct it. */
  | { readonly kind: "proxy"; readonly variable: string; readonly server: UpdateProxyServer }
  /** The environment names a proxy that cannot be used. The request must not go out some other way. */
  | { readonly kind: "unusable"; readonly variable: string };

/** The proxy refused, failed or could not be reached. Never carries the proxy's address or credentials. */
export class UpdateProxyError extends UpdateDiagnostic {
  /** Chromium's name of the failure (ERR_TUNNEL_CONNECTION_FAILED). */
  readonly code: string;

  /** `variable`: the environment variable that names the proxy, or null for this computer's proxy settings. */
  constructor(code: string, variable: string | null) {
    if (variable === null) super("updateProxyUnreachable");
    else super("updateProxyVariableUnreachable", { variable });
    this.code = code;
  }
}

/** Proxy schemes as the environment writes them, with their name in Chromium's rules and answers. */
const SCHEMES: Readonly<Record<string, { readonly rule: string; readonly resolved: string; readonly port: number }>> = {
  http: { rule: "http", resolved: "PROXY", port: 80 },
  https: { rule: "https", resolved: "HTTPS", port: 443 },
  socks: { rule: "socks5", resolved: "SOCKS5", port: 1080 },
  socks5: { rule: "socks5", resolved: "SOCKS5", port: 1080 },
  socks5h: { rule: "socks5", resolved: "SOCKS5", port: 1080 },
  socks4: { rule: "socks4", resolved: "SOCKS", port: 1080 },
  socks4a: { rule: "socks4", resolved: "SOCKS", port: 1080 },
};

/** The variable set for `name`: lowercase like curl, then uppercase, then any other case. */
function readEnv(env: UpdateProxyEnv, name: string): { readonly variable: string; readonly value: string } | undefined {
  const others = Object.keys(env).filter((key) => key.toLowerCase() === name);
  for (const key of [name, name.toUpperCase(), ...others]) {
    const value = env[key]?.trim();
    if (value) return { variable: key, value };
  }
  return undefined;
}

function decode(value: string): string {
  try {
    // A "%" that starts no escape is one the person typed as it is.
    return decodeURIComponent(value.replace(/%(?![0-9a-f]{2})/giu, "%25"));
  } catch {
    return value;
  }
}

/** The proxy a variable names ("http://user:password@host:port", or without the scheme), or null when it names none. */
export function parseProxyServer(value: string): UpdateProxyServer | null {
  const [, name = "http", rest = ""] = /^(?:([a-z][a-z0-9+.-]*):\/\/)?(.*)$/isu.exec(value) ?? [];
  const scheme = Object.hasOwn(SCHEMES, name.toLowerCase()) ? SCHEMES[name.toLowerCase()] : undefined;
  if (scheme === undefined) return null;
  let url: URL;
  try {
    // Always read as http, so the host is normalized the same way for every scheme.
    url = new URL(`http://${rest}`);
  } catch {
    return null;
  }
  // URL drops a written ":80", which is not the default port of the other schemes.
  const port = Number(url.port) || (/:0*80$/u.test(rest.split(/[/?#]/u, 1)[0] ?? "") ? 80 : scheme.port);
  return {
    rules: `${scheme.rule}://${url.hostname}:${port}`,
    resolved: `${scheme.resolved} ${url.hostname}:${port}`,
    host: bareHost(url.hostname),
    port,
    credentials: url.username === "" && url.password === "" ? null : { username: decode(url.username), password: decode(url.password) },
  };
}

/** A host name to compare: lowercase, no IPv6 brackets, no trailing dot. */
export function bareHost(host: string): string {
  return host.toLowerCase().replace(/^\[|\]$/gu, "").replace(/\.$/u, "");
}

function sameAddress(entry: string, host: string): boolean {
  const [address = "", prefix, extra] = entry.split("/");
  const family = (value: string) => (isIP(value) === 6 ? "ipv6" : "ipv4");
  if (extra !== undefined || isIP(address) === 0) return false;
  if (prefix !== undefined && !/^\d{1,3}$/u.test(prefix)) return false;
  const list = new BlockList();
  try {
    if (prefix === undefined) list.addAddress(address, family(address));
    else list.addSubnet(address, Number(prefix), family(address));
  } catch {
    return false;
  }
  return list.check(host, family(host));
}

/**
 * NO_PROXY: hosts separated by commas or spaces. "example.com", ".example.com" and "*.example.com" all name the host and its
 * subdomains, a port narrows an entry, addresses may be ranges (10.0.0.0/8), and "*" is every host.
 */
function bypassesProxy(target: URL, noProxy: string): boolean {
  const host = bareHost(target.hostname);
  const port = target.port || (target.protocol === "https:" ? "443" : "80");
  return noProxy.split(/[\s,]+/u).some((raw) => {
    if (raw === "") return false;
    if (raw === "*") return true;
    const [, name = raw, entryPort] = /^(\[[^\]]*\]|[^:]*):(\d+)$/u.exec(raw) ?? [];
    if (entryPort !== undefined && Number(entryPort) !== Number(port)) return false;
    const entry = bareHost(name).replace(/^\*?\./u, "");
    if (entry === "") return false;
    return isIP(host) !== 0 ? sameAddress(entry, host) : host === entry || host.endsWith(`.${entry}`);
  });
}

export function resolveUpdateProxyRoute(target: URL, env: UpdateProxyEnv): UpdateProxyRoute {
  // Only this computer can reach its own loopback address.
  if (isLoopbackHost(target.hostname)) return { kind: "direct" };
  if (bypassesProxy(target, readEnv(env, "no_proxy")?.value ?? "")) return { kind: "direct" };
  const found = readEnv(env, target.protocol === "https:" ? "https_proxy" : "http_proxy") ?? readEnv(env, "all_proxy");
  if (found === undefined) return { kind: "system" };
  const server = parseProxyServer(found.value);
  return server === null ? { kind: "unusable", variable: found.variable } : { kind: "proxy", variable: found.variable, server };
}
