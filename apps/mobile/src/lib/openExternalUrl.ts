import { APP_SCHEMES } from "@goat2/client/mobile-app-identity";
import * as Schema from "effect/Schema";
import { Linking } from "react-native";

import { shouldHandleAppLink } from "./appLinking";

const ExternalUrlTarget = Schema.Literals([
  "file-preview",
  "markdown-link",
  "pull-request",
  "provider-auth",
  "mcp-app",
  "goat-bot-link",
  "external-link",
  "internal-app-link",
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
 * Fail-closed internal app-route allowlist for first-party surfaces such as home-screen widgets.
 * Allows ONLY this app's own configured custom schemes (`APP_SCHEMES`) with an explicit route path,
 * no embedded credentials, no control characters, no `..` traversal, and passing `shouldHandleAppLink`.
 * Never use this for untrusted external/webview/markdown URLs — keep those on `tryOpenExternalUrl`.
 */
export function isAllowedInternalAppUrl(url: string): boolean {
  if (typeof url !== "string" || url.length === 0 || url.trim() !== url || hasControlChar(url)) {
    return false;
  }
  if (!/^[a-z][a-z\d+.-]*:\/\//i.test(url)) {
    return false;
  }
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  const scheme = parsed.protocol.replace(/:$/, "").toLowerCase();
  if (!(APP_SCHEMES as ReadonlyArray<string>).includes(scheme)) {
    return false;
  }
  if (parsed.username !== "" || parsed.password !== "") {
    return false;
  }
  if (parsed.hostname.length === 0 && parsed.pathname.replace(/^\/+/, "").length === 0) {
    return false;
  }
  const rawWithoutQuery = url.split(/[?#]/, 1)[0] ?? "";
  const rawAfterScheme = rawWithoutQuery.replace(/^[a-z][a-z\d+.-]*:\/\//i, "");
  if (/(?:^|\/)(?:\.\.|%2e%2e|%2e\.|\.%2e)(?:\/|$)/i.test(rawAfterScheme)) {
    return false;
  }
  if (/(?:^|\/)\.\.(?:\/|$)/.test(parsed.pathname)) {
    return false;
  }
  return shouldHandleAppLink(url, true);
}

/**
 * Opens an internally generated first-party app route (e.g. `goat2://settings/usage?tab=limits`
 * from Android home-screen widgets) while keeping `tryOpenExternalUrl` strictly fail-closed for
 * all external/webview callers.
 */
export async function tryOpenInternalAppUrl(
  url: string,
  target: ExternalUrlTarget = "internal-app-link",
): Promise<boolean> {
  if (!isAllowedInternalAppUrl(url)) {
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
