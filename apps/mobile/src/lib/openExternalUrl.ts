import * as Schema from "effect/Schema";
import { Linking } from "react-native";

const ExternalUrlTarget = Schema.Literals([
  "file-preview",
  "markdown-link",
  "pull-request",
  "provider-auth",
  "mcp-app",
  "goat-bot-link",
  "external-link",
]);

export type ExternalUrlTarget = typeof ExternalUrlTarget.Type;

export class ExternalUrlOpenError extends Schema.TaggedError<ExternalUrlOpenError>()(
  "ExternalUrlOpenError",
  {
    target: ExternalUrlTarget,
    scheme: Schema.String,
    host: Schema.optional(Schema.String),
    cause: Schema.Defect(),
  },
) {
  override get message(): string {
    return `Failed to open ${this.target} URL with the ${this.scheme} scheme.`;
  }
}

function externalUrlMetadata(url: string): { readonly scheme: string; readonly host?: string } {
  try {
    const parsed = new URL(url);
    return {
      scheme: parsed.protocol.replace(/:$/, "") || "unknown",
      host: parsed.hostname || undefined,
    };
  } catch {
    return {
      scheme: /^([a-z][a-z\d+.-]*):/i.exec(url)?.[1]?.toLowerCase() ?? "unknown",
    };
  }
}

export interface OpenExternalUrlOptions {
  readonly allowMailto?: boolean;
}

function hasControlChar(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

/**
 * Fail-closed external URL allowlist for `Linking.openURL`.
 * Allows only `https:` and `http:` by default (and `mailto:` only when explicitly opted in).
 * Rejects `javascript:`, `file:`, `data:`, `tel:`, `sms:`, `itms-services:`, `intent:`,
 * arbitrary custom OS URI schemes, embedded credentials, control characters, and relative URLs.
 */
export function isAllowedExternalUrl(url: string, options?: OpenExternalUrlOptions): boolean {
  if (typeof url !== "string" || url.length === 0 || url.trim() !== url || hasControlChar(url)) {
    return false;
  }
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  if (parsed.protocol === "https:" || parsed.protocol === "http:") {
    return (
      /^https?:\/\//i.test(url) &&
      parsed.hostname.length > 0 &&
      parsed.username === "" &&
      parsed.password === ""
    );
  }
  if (options?.allowMailto === true && parsed.protocol === "mailto:") {
    return (
      /^mailto:/i.test(url) && (parsed.pathname.trim().length > 0 || parsed.search.length > 1)
    );
  }
  return false;
}

export async function tryOpenExternalUrl(
  url: string,
  target: ExternalUrlTarget = "external-link",
  options?: OpenExternalUrlOptions,
): Promise<boolean> {
  if (!isAllowedExternalUrl(url, options)) {
    return false;
  }
  try {
    await Linking.openURL(url);
    return true;
  } catch (cause) {
    const error = new ExternalUrlOpenError({ target, ...externalUrlMetadata(url), cause });
    console.error(error.message, {
      _tag: error._tag,
      target: error.target,
      scheme: error.scheme,
      host: error.host,
      stack: error.stack,
    });
    return false;
  }
}

/**
 * For a link in rendered text, such as a pull request body: opens web and mail links only.
 */
export async function tryOpenWebLink(
  url: string,
  target: ExternalUrlTarget = "external-link",
): Promise<boolean> {
  return tryOpenExternalUrl(url, target, { allowMailto: true });
}
