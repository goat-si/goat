// What the browser itself says about a page, told in GOAT's own words.
//
// Its messages can hold a cookie, a typed address, inline code or a nonce, so no part of their text leaves the browser.
// Three kinds are recognised, and only a directive's name and the hosts of the addresses in them are passed on.

import type { AttachedTabRuntime } from "./debuggerPolicy.ts";
import { isRecord } from "./protocol.ts";
import { classifySensitivePageUrl } from "./sensitiveSurface.ts";

/** A page can make a message as long as it likes. */
const MAX_READ_UNITS = 8_192;
/** Different ones told of one document. The others are only counted. */
const MAX_TOLD = 100;
/** The same one again this soon says nothing new. */
const REPEAT_MS = 1_000;
const CORS = /^Access to [\w ]+ at '([^']*)' (?:\(redirected from '[^']*'\) )?from origin '([^']*)' has been blocked by CORS policy: /u;
const MIXED = /^Mixed Content: The page at '([^']*)' was loaded over HTTPS, but [\w ,-]+ '([^']*)'/u;
const POLICY = /violates the following (report-only )?Content Security Policy directive(?::| because (?:neither )?'unsafe-eval'[^"]*)? ["']([a-z-]+)[ "';]/u;
const DIRECTIVE = /^(?:(?:default|script|style|img|font|connect|media|object|frame|child|worker|manifest)-src(?:-elem|-attr)?|frame-ancestors|form-action|base-uri|trusted-types|require-trusted-types-for)$/u;

export function originOf(address: unknown): string | undefined {
  if (typeof address !== "string" || !URL.canParse(address)) return undefined;
  const { origin } = new URL(address);
  return origin === "null" ? undefined : origin;
}

/** The host alone: the masking of log lines replaces whole addresses. A page chooses hosts too, so not just any. */
const hostOf = (address: unknown): string | undefined => /^\w+:\/\/([\w.:[\]-]{1,100})$/u.exec(originOf(address) ?? "")?.[1];

function told(text: string, source: unknown, url: unknown): { readonly text: string; readonly page: string | undefined } | undefined {
  const [, asked, from] = CORS.exec(text) ?? [];
  if (from !== undefined) {
    const reason = text.includes("No 'Access-Control-Allow-Origin' header is present") ? " The answer has no Access-Control-Allow-Origin header." : "";
    return { text: "CORS blocked a request to " + (hostOf(asked) ?? "another address") + "." + reason, page: originOf(from) };
  }
  const [, page, insecure] = MIXED.exec(text) ?? [];
  if (page !== undefined) return { text: "Mixed content: the page asked for something insecure from " + (hostOf(insecure) ?? "another address") + ".", page: originOf(page) };
  const [, isReport, directive = ""] = POLICY.exec(text) ?? [];
  if (source !== "security" || !DIRECTIVE.test(directive)) return undefined;
  const blocked = hostOf(/^[^'"]*'(\w+:\/\/[^']*)'/u.exec(text)?.[1]) ?? "something in the page";
  return { text: "Content Security Policy " + directive + (isReport || text.includes("The policy is report-only") ? " would block " : " blocked ") + blocked + ".", page: originOf(url) };
}

/**
 * The entry for the host, or undefined for a message that stays here. Chrome repeats all it kept to a new session, and for
 * a page back from its cache, so only what is newer than the last one counts. One about a frame of another origin, or of
 * nobody known, goes without its text. Nothing is told unless `mayTell`, and what is not told now is not told later.
 */
export function browserMessage({ entry }: Record<string, unknown>, runtime: Pick<AttachedTabRuntime, "messagesSince" | "messagesTold" | "pageOrigin">, mayTell: boolean): Record<string, unknown> | undefined {
  if (!isRecord(entry)) return undefined;
  const { level, source, text, timestamp, url } = entry;
  if (typeof text !== "string" || typeof timestamp !== "number" || !(timestamp > runtime.messagesSince)) return undefined;
  runtime.messagesSince = timestamp;
  if (!mayTell) return undefined;
  if (typeof url === "string" && classifySensitivePageUrl(url) !== null) return undefined;
  const message = told(text.slice(0, MAX_READ_UNITS), source, url);
  if (!message) return undefined;
  const { messagesTold } = runtime;
  const toldAt = messagesTold.get(message.text);
  if (message.page === undefined || message.page !== runtime.pageOrigin || (toldAt === undefined && messagesTold.size >= MAX_TOLD)) return { entry: { timestamp } };
  if (toldAt !== undefined && timestamp - toldAt < REPEAT_MS) return undefined;
  messagesTold.set(message.text, timestamp);
  return { entry: { level, timestamp, text: message.text } };
}
