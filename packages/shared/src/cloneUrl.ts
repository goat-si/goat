import { parseCloneUrl, type CloneProtocol } from "@goat2/client/runtime/shared/cloneUrl";

export * from "@goat2/client/runtime/shared/cloneUrl";

// Only tests call the functions below, so they stay here instead of shipping in @goat2/client without a caller.
export function cloneUrlProtocol(url: string): CloneProtocol | null {
  return parseCloneUrl(url)?.protocol ?? null;
}

/**
 * Rewrites a clone URL to the other protocol, because the target machine may
 * only have SSH keys or only an HTTPS credential helper. Returns null when the
 * URL cannot be rewritten safely, such as a custom port.
 */
export function cloneUrlForProtocol(url: string, protocol: CloneProtocol): string | null {
  const parsed = parseCloneUrl(url);
  if (!parsed) return null;
  if (parsed.protocol === protocol) return url.trim();
  if (parsed.customPort) return null;
  // Azure's transports use different hosts and put the repository marker in
  // different positions; changing only the scheme produces an invalid clone URL.
  if (parsed.protocol === "ssh" && parsed.host.toLowerCase() === "ssh.dev.azure.com") {
    const azure = /^v3\/([^/?#]+)\/([^/?#]+)\/([^/?#]+)$/.exec(parsed.path);
    return azure ? `https://dev.azure.com/${azure[1]}/${azure[2]}/_git/${azure[3]}` : null;
  }
  if (parsed.protocol === "https" && parsed.host.toLowerCase() === "dev.azure.com") {
    const azure = /^([^/?#]+)\/([^/?#]+)\/_git\/([^/?#]+)$/.exec(parsed.path);
    return azure ? `git@ssh.dev.azure.com:v3/${azure[1]}/${azure[2]}/${azure[3]}` : null;
  }
  // Bitbucket Cloud serves SSH only from `ssh.bitbucket.org` and HTTPS only from `bitbucket.org`.
  const host = /^(?:(?:alt)?ssh\.)?bitbucket\.org$/i.test(parsed.host)
    ? protocol === "ssh"
      ? "ssh.bitbucket.org"
      : "bitbucket.org"
    : parsed.host;
  // SCP paths are literal; URI paths use percent escapes.
  try {
    if (protocol === "ssh") return `git@${host}:${decodeURIComponent(parsed.path)}`;
    const path = parsed.scp
      ? parsed.path.split("/").map(encodeURIComponent).join("/")
      : parsed.path.replaceAll("#", "%23").replaceAll("?", "%3F");
    return `https://${host}/${path}`;
  } catch {
    return null;
  }
}
