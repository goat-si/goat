/**
 * Agents mention an artifact in Markdown as `[title](goat-artifact://v1/<artifactId>)`, as they mention a thread with
 * goat-thread://v1/ (threadLinks.ts). `?version=<n>` names one version and `?host=<node id>` the machine that keeps it.
 * The link only names the artifact: opening it goes through the host's own artifact reads and their checks.
 * The phone reads the same grammar in crates/goat2-client-markdown/src/links.rs (vectors in artifactLinks.vectors.json).
 */
export const ARTIFACT_LINK_PROTOCOL = "goat-artifact";
const ARTIFACT_LINK_PREFIX = `${ARTIFACT_LINK_PROTOCOL}://v1/`;

export interface ArtifactLink {
  readonly artifactId: string;
  /** The version to show; null shows the latest. */
  readonly version: number | null;
  /** The mesh node id of the machine that keeps it; null when the link names none. */
  readonly host: string | null;
}

const ARTIFACT_LINK = /^goat-artifact:\/\/v1\/(art_[0-9a-f]{32})(?:\?([^?#]+))?$/;
const VERSION = /^[1-9][0-9]{0,8}$/;
/** goat2-contracts machine.rs valid_id, no longer than a popout page takes (threadPopoutLocation.ts). */
const HOST = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

/** The artifact a link names, or null: an unknown, repeated or malformed part makes it no artifact link. */
export function parseArtifactLinkHref(href: string): ArtifactLink | null {
  const match = ARTIFACT_LINK.exec(href);
  if (!match?.[1]) return null;
  let version: number | null = null;
  let host: string | null = null;
  for (const part of match[2]?.split("&") ?? []) {
    const equals = part.indexOf("=");
    const name = part.slice(0, Math.max(equals, 0));
    const value = part.slice(equals + 1);
    if (name === "version" && version === null && VERSION.test(value)) version = Number(value);
    else if (name === "host" && host === null && HOST.test(value)) host = value;
    else return null;
  }
  return { artifactId: match[1], version, host };
}

export function artifactLinkHref(link: {
  readonly artifactId: string;
  readonly version?: number | null | undefined;
  readonly host?: string | null | undefined;
}): string {
  const query = [
    link.version == null ? null : `version=${link.version}`,
    link.host == null ? null : `host=${link.host}`,
  ].filter((part) => part !== null);
  return ARTIFACT_LINK_PREFIX + link.artifactId + (query.length > 0 ? `?${query.join("&")}` : "");
}

/** What could end a Markdown label, start code, markup or another link in it, or turn its direction. */
const LABEL_MARKUP = /[[\]\\`<>*_~$&@|^\u0000-\u001f\u007f-\u009f\u200b\u200e\u200f\u2028-\u202e\u2066-\u2069\ufeff]/g;

/** A title as plain words inside a link's label (goat2-host-ports mcp/artifacts.rs writes the same). */
export function artifactLinkLabel(title: string): string {
  return title
    .replace(LABEL_MARKUP, " ")
    .replaceAll("://", " ")
    .replace(/(www)\./gi, "$1 ")
    .replace(/ +/g, " ")
    .replace(/^ | $/g, "");
}

/** The Markdown link, for copying a chip as the text that makes it. */
export function formatArtifactLink(link: Parameters<typeof artifactLinkHref>[0], title: string): string {
  return `[${artifactLinkLabel(title) || link.artifactId}](${artifactLinkHref(link)})`;
}
