// Extension-side webRequest / webNavigation / tabs / CDP DNS-rebinding & private-IP guard.
// Shares IP & host classification with UrlGuard (zero duplicate logic).
//
// Defense layers:
// 1. Pre-request & redirect hop URL validation (webRequest.onBeforeRequest / onBeforeRedirect,
//    webNavigation.onBeforeNavigate / onCommitted, tabs.onUpdated, CDP Page.frameNavigated).
// 2. Resolved-IP DNS-rebinding detection (webRequest.onResponseStarted / onBeforeRedirect `ip`,
//    CDP Network.responseReceived `response.remoteIPAddress`, and CDP Network.requestWillBeSent
//    `redirectResponse.remoteIPAddress`).
// 3. Pinning drift tracking: public-IP-A -> public-IP-B CDN/dual-stack rotation stays allowed,
//    while public hostname -> private/loopback/metadata IP immediately quarantines the hostname
//    and triggers fail-closed debugger detach on tracked tabs.

import {
  classifyHostname,
  classifyIpAddress,
  normalizeHostToken,
  type UrlGuard,
} from "./urlGuard.ts";

export const WEB_REQUEST_URL_FILTER_PATTERNS: readonly string[] = ["http://*/*", "https://*/*"];

const MAX_PINNED_PUBLIC_HOSTS = 2_048;

export type NetworkGuardReason =
  | "dns_rebinding_detected"
  | "private_ip_blocked"
  | "metadata_ip_blocked"
  | "blocked_navigation"
  | "blocked_redirect";

export interface NetworkViolation {
  readonly tabId: number;
  readonly url: string;
  readonly hostname: string;
  readonly resolvedIp?: string;
  readonly reason: NetworkGuardReason;
  readonly message: string;
  readonly source:
    | "web_request_before"
    | "web_request_redirect"
    | "web_request_response"
    | "web_navigation"
    | "tabs_updated"
    | "cdp_network"
    | "cdp_navigation";
}

export interface NetworkNavigationGuardDeps {
  readonly isTrackedOrAttachedTab: (tabId: number) => boolean;
  readonly onViolation: (violation: NetworkViolation) => void;
  readonly onQuarantineUpdated?: () => void;
  readonly isFileSchemeAllowed?: () => boolean;
}

function isIgnorableSubresourceUrl(rawUrl: string): boolean {
  const lower = rawUrl.trim().toLowerCase();
  return (
    lower.startsWith("data:") ||
    lower.startsWith("blob:") ||
    lower === "about:blank" ||
    lower === "about:srcdoc"
  );
}

function parseHttpHostnameAndPort(rawUrl: string): {
  readonly hostname: string;
  readonly effectivePort: string;
} | null {
  try {
    const parsed = new URL(rawUrl);
    const scheme = parsed.protocol.toLowerCase();
    if (scheme !== "http:" && scheme !== "https:") return null;
    const hostname = normalizeHostToken(parsed.hostname);
    if (hostname.length === 0) return null;
    const effectivePort = parsed.port !== "" ? parsed.port : scheme === "https:" ? "443" : "80";
    return { hostname, effectivePort };
  } catch {
    return null;
  }
}

export class NetworkNavigationGuard {
  private readonly urlGuard: UrlGuard;
  private readonly deps: NetworkNavigationGuardDeps;
  private readonly publicHostPins = new Map<string, string>();

  constructor(urlGuard: UrlGuard, deps: NetworkNavigationGuardDeps) {
    this.urlGuard = urlGuard;
    this.deps = deps;
  }

  /**
   * Evaluate a navigation or request URL against UrlGuard.
   * Returns violation if blocked (and notifies onViolation only for tracked/attached tabs).
   */
  inspectUrl(
    tabId: number,
    rawUrl: string | undefined,
    source: NetworkViolation["source"],
    options: {
      readonly allowAboutBlank?: boolean;
      readonly allowAboutSrcdoc?: boolean;
      readonly allowFileScheme?: boolean;
    } = {},
  ): NetworkViolation | null {
    if (tabId < 0 || !this.deps.isTrackedOrAttachedTab(tabId)) {
      return null;
    }
    if (!rawUrl || rawUrl.trim().length === 0) {
      return null;
    }
    const effectiveOptions = {
      ...options,
      allowFileScheme: options.allowFileScheme ?? this.deps.isFileSchemeAllowed?.() ?? false,
    };
    const decision = this.urlGuard.checkUrl(rawUrl, effectiveOptions);
    if (decision.allowed) {
      return null;
    }
    const parsed = parseHttpHostnameAndPort(rawUrl);
    const violation: NetworkViolation = {
      tabId,
      url: rawUrl,
      hostname: parsed?.hostname ?? "",
      reason: source === "web_request_redirect" ? "blocked_redirect" : "blocked_navigation",
      message: decision.message,
      source,
    };
    this.deps.onViolation(violation);
    return violation;
  }

  /**
   * Evaluate a resolved remote IP address observed for `rawUrl` (from `webRequest` `details.ip`
   * or CDP `response.remoteIPAddress` / `redirectResponse.remoteIPAddress`).
   *
   * Security invariant (P1-1): allowlist checks match ONLY the REQUEST hostname, NEVER the
   * resolved IP, so allowlisting `127.0.0.1` never lets `evil.com` rebind to `127.0.0.1`.
   */
  inspectResolvedIp(
    tabId: number,
    rawUrl: string | undefined,
    rawIp: string | undefined,
    source: NetworkViolation["source"],
    options: { readonly isSubresource?: boolean } = {},
  ): NetworkViolation | null {
    if (tabId < 0 || !this.deps.isTrackedOrAttachedTab(tabId)) {
      return null;
    }
    if (!rawUrl || rawUrl.trim().length === 0) {
      return null;
    }
    const isSubresource = options.isSubresource === true;
    // Inline data:/blob:/about:srcdoc subresources on normal pages have no network host/IP.
    if (isSubresource && isIgnorableSubresourceUrl(rawUrl)) {
      return null;
    }
    // Empty/missing IP (disk/memory cache hits, local resources) skips IP check while still checking URL.
    if (!rawIp || rawIp.trim().length === 0) {
      return this.inspectUrl(tabId, rawUrl, source, {
        allowAboutBlank: true,
        allowAboutSrcdoc: isSubresource,
      });
    }

    const hostInfo = parseHttpHostnameAndPort(rawUrl);
    if (!hostInfo) {
      return this.inspectUrl(tabId, rawUrl, source, {
        allowAboutBlank: true,
        allowAboutSrcdoc: isSubresource,
      });
    }

    const ipClass = classifyIpAddress(rawIp);
    if (ipClass === null) {
      // Unrecognized/malformed non-empty IP fails closed.
      const violation: NetworkViolation = {
        tabId,
        url: rawUrl,
        hostname: hostInfo.hostname,
        resolvedIp: rawIp,
        reason: "private_ip_blocked",
        message: `Refused unrecognized resolved IP "${rawIp}" for host "${hostInfo.hostname}".`,
        source,
      };
      this.deps.onViolation(violation);
      return violation;
    }

    // 1. Metadata & link-local IPs are PERMANENTLY blocked (never allowlistable).
    if (ipClass === "metadata_or_link_local") {
      if (classifyHostname(hostInfo.hostname) === "public") {
        this.urlGuard.quarantineReboundHost(hostInfo.hostname, rawIp);
        this.deps.onQuarantineUpdated?.();
      }
      const violation: NetworkViolation = {
        tabId,
        url: rawUrl,
        hostname: hostInfo.hostname,
        resolvedIp: rawIp,
        reason: "metadata_ip_blocked",
        message: `Blocked connection to metadata/link-local IP "${rawIp}" for host "${hostInfo.hostname}".`,
        source,
      };
      this.deps.onViolation(violation);
      return violation;
    }

    // 2. Private/loopback/RFC1918/CGNAT/ULA/unspecified/reserved IPs:
    //    allowed ONLY when the REQUEST hostname itself is explicitly user-allowlisted.
    if (ipClass === "private_or_loopback") {
      const requestHostAllowlisted = this.urlGuard.isRequestHostAllowlistedForPrivate(
        hostInfo.hostname,
        hostInfo.effectivePort,
      );
      if (!requestHostAllowlisted) {
        const hostClass = classifyHostname(hostInfo.hostname);
        const wasPinnedPublic = this.publicHostPins.has(hostInfo.hostname);
        const isRebinding = hostClass === "public" || wasPinnedPublic;
        if (isRebinding) {
          this.urlGuard.quarantineReboundHost(hostInfo.hostname, rawIp);
          this.deps.onQuarantineUpdated?.();
        }
        const violation: NetworkViolation = {
          tabId,
          url: rawUrl,
          hostname: hostInfo.hostname,
          resolvedIp: rawIp,
          reason: isRebinding ? "dns_rebinding_detected" : "private_ip_blocked",
          message: isRebinding
            ? `DNS rebinding blocked: public host "${hostInfo.hostname}" resolved to private/internal IP "${rawIp}".`
            : `Private/loopback IP "${rawIp}" for "${hostInfo.hostname}" is blocked unless explicitly allowlisted.`,
          source,
        };
        this.deps.onViolation(violation);
        return violation;
      }
      // Still run inspectUrl so quarantine, blockedHosts, and raw-authority rules apply.
      return this.inspectUrl(tabId, rawUrl, source, {
        allowAboutBlank: true,
        allowAboutSrcdoc: isSubresource,
      });
    }

    // 3. Public IP: update bounded pin map (public-IP-A -> public-IP-B CDN rotation stays allowed).
    if (classifyHostname(hostInfo.hostname) === "public") {
      this.recordPublicPin(hostInfo.hostname, rawIp);
    }
    return this.inspectUrl(tabId, rawUrl, source, {
      allowAboutBlank: true,
      allowAboutSrcdoc: isSubresource,
    });
  }

  handleWebRequestBefore(
    details: chrome.webRequest.WebRequestDetails,
  ): chrome.webRequest.BlockingResponse | undefined {
    const violation = this.inspectUrl(details.tabId, details.url, "web_request_before", {
      allowAboutBlank: true,
    });
    return violation ? { cancel: true } : undefined;
  }

  handleWebRequestRedirect(details: chrome.webRequest.WebRedirectionResponseDetails): void {
    const sourceViolation = this.inspectResolvedIp(
      details.tabId,
      details.url,
      details.ip,
      "web_request_redirect",
    );
    if (sourceViolation) return;
    this.inspectUrl(details.tabId, details.redirectUrl, "web_request_redirect", {
      allowAboutBlank: true,
    });
  }

  handleWebRequestResponseStarted(details: chrome.webRequest.WebRequestDetails): void {
    this.inspectResolvedIp(details.tabId, details.url, details.ip, "web_request_response");
  }

  handleWebNavigation(details: chrome.webNavigation.WebNavigationDetails): void {
    const isSubframe = details.frameId !== 0;
    this.inspectUrl(details.tabId, details.url, "web_navigation", {
      allowAboutBlank: true,
      allowAboutSrcdoc: isSubframe,
    });
  }

  handleTabUpdated(
    tabId: number,
    changeInfo: chrome.tabs.TabChangeInfo,
    tab: chrome.tabs.Tab,
    allowFileScheme: boolean = false,
  ): NetworkViolation | null {
    const opts = { allowAboutBlank: true, allowFileScheme };
    if (changeInfo.url) {
      const v = this.inspectUrl(tabId, changeInfo.url, "tabs_updated", opts);
      if (v) return v;
    }
    if (tab.pendingUrl) {
      const v = this.inspectUrl(tabId, tab.pendingUrl, "tabs_updated", opts);
      if (v) return v;
    }
    if (tab.url) {
      return this.inspectUrl(tabId, tab.url, "tabs_updated", opts);
    }
    return null;
  }

  handleCdpEvent(
    tabId: number,
    method: string,
    params: Readonly<Record<string, unknown>>,
  ): NetworkViolation | null {
    const isDocument = params["type"] === "Document";
    if (method === "Network.responseReceived") {
      const response = params["response"];
      if (typeof response === "object" && response !== null && !Array.isArray(response)) {
        const rec = response as Record<string, unknown>;
        const url = typeof rec["url"] === "string" ? rec["url"] : undefined;
        const remoteIp =
          typeof rec["remoteIPAddress"] === "string" ? rec["remoteIPAddress"] : undefined;
        return this.inspectResolvedIp(tabId, url, remoteIp, "cdp_network", {
          isSubresource: !isDocument,
        });
      }
      return null;
    }

    if (method === "Network.requestWillBeSent") {
      const redirectResponse = params["redirectResponse"];
      if (
        typeof redirectResponse === "object" &&
        redirectResponse !== null &&
        !Array.isArray(redirectResponse)
      ) {
        const redir = redirectResponse as Record<string, unknown>;
        const redirUrl = typeof redir["url"] === "string" ? redir["url"] : undefined;
        const redirIp =
          typeof redir["remoteIPAddress"] === "string" ? redir["remoteIPAddress"] : undefined;
        const v1 = this.inspectResolvedIp(tabId, redirUrl, redirIp, "cdp_network", {
          isSubresource: !isDocument,
        });
        if (v1) return v1;
      }
      const req = params["request"];
      if (typeof req === "object" && req !== null && !Array.isArray(req)) {
        const reqUrl = (req as Record<string, unknown>)["url"];
        if (typeof reqUrl === "string") {
          if (!isDocument && isIgnorableSubresourceUrl(reqUrl)) {
            return null;
          }
          return this.inspectUrl(tabId, reqUrl, "cdp_network", {
            allowAboutBlank: true,
            allowAboutSrcdoc: !isDocument,
          });
        }
      }
      return null;
    }

    if (method === "Page.frameNavigated") {
      const frame = params["frame"];
      if (typeof frame === "object" && frame !== null && !Array.isArray(frame)) {
        const frameRec = frame as Record<string, unknown>;
        const frameUrl = frameRec["url"];
        const isSubframe = frameRec["parentId"] !== undefined && frameRec["parentId"] !== null;
        if (typeof frameUrl === "string") {
          return this.inspectUrl(tabId, frameUrl, "cdp_navigation", {
            allowAboutBlank: true,
            allowAboutSrcdoc: isSubframe,
          });
        }
      }
    }

    return null;
  }

  private recordPublicPin(hostname: string, ip: string): void {
    if (this.publicHostPins.has(hostname)) {
      this.publicHostPins.delete(hostname);
    } else if (this.publicHostPins.size >= MAX_PINNED_PUBLIC_HOSTS) {
      const oldest = this.publicHostPins.keys().next().value;
      if (oldest !== undefined) {
        this.publicHostPins.delete(oldest);
      }
    }
    this.publicHostPins.set(hostname, ip);
  }
}
