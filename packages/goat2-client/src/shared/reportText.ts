// Cleans a text that a person typed for a problem report when no host is there to do it. The host version is
// crates/goat2-host-diagnostics/src/problem_report_scrub.rs. Both answer the cases of its tests/fixtures/report-text.json.

import { scrubIdentifiers } from "./identifiers.ts";
import { redactSecretText } from "./secretText.ts";

const SECRET = "[REDACTED]";
const QUERY = "?[REDACTED_QUERY]";

interface Scrubbed {
  readonly text: string;
  readonly hits: number;
}

export interface CleanReportText {
  readonly text: string;
  readonly secrets: number;
  readonly urls: number;
  readonly identifiers: number;
  readonly emails: number;
  readonly paths: number;
}

/**
 * Where a link ends: at a space or quote, and before the punctuation of the sentence around it. Another link ends it, but not
 * inside its parameters.
 */
function urlEnd(text: string, start: number): number {
  let open = { ")": 0, "]": 0, "}": 0 };
  let inQuery = false;
  let end = start;
  for (; end < text.length && !/[ \t\n\f\r"<>\x60]/.test(text.charAt(end)); end += 1) {
    const char = text.charAt(end);
    if (!inQuery && end > start && /^https?:\/\//i.test(text.slice(end, end + 8))) break;
    if (!inQuery && (char === "?" || char === "#")) {
      inQuery = true;
      open = { ")": 0, "]": 0, "}": 0 };
    }
    if (char === "(") open[")"] += 1;
    else if (char === "[") open["]"] += 1;
    else if (char === "{") open["}"] += 1;
    else if (char === ")" || char === "]" || char === "}") open[char] -= 1;
  }
  while (end > start) {
    const char = text.charAt(end - 1);
    if (char === ")" || char === "]" || char === "}") {
      if (open[char] >= 0) break;
      open[char] += 1;
    } else if (!",'.;:!".includes(char)) {
      break;
    }
    end -= 1;
  }
  return end;
}

/** Takes the user part and everything from the first "?" or "#" out of http links. */
function scrubUrls(text: string): Scrubbed {
  const scheme = /https?:\/\//gi;
  const out: string[] = [];
  let copied = 0;
  let hits = 0;
  for (let found = scheme.exec(text); found; found = scheme.exec(text)) {
    const start = found.index + found[0].length;
    const end = urlEnd(text, start);
    const url = text.slice(start, end);
    const query = url.search(/[?#]/);
    const authority = url.slice(0, url.search(/[/?#]|$/));
    const at = authority.lastIndexOf("@");
    out.push(text.slice(copied, start));
    if (at >= 0 && authority.slice(0, at) !== SECRET) {
      out.push(SECRET, "@");
      hits += 1;
    } else {
      out.push(url.slice(0, at + 1));
    }
    out.push(url.slice(at + 1, query < 0 ? url.length : query));
    if (query >= 0) {
      out.push(QUERY);
      if (url.slice(query) !== QUERY) hits += 1;
    }
    copied = end;
    scheme.lastIndex = end;
  }
  out.push(text.slice(copied));
  return { text: out.join(""), hits };
}

function scrubEmails(text: string): Scrubbed {
  const out: string[] = [];
  let copied = 0;
  let hits = 0;
  for (let at = text.indexOf("@"); at >= 0; at = text.indexOf("@", Math.max(at + 1, copied))) {
    let start = at;
    while (start > copied && /[A-Za-z0-9._%+-]/.test(text.charAt(start - 1))) start -= 1;
    let end = at + 1;
    while (end < text.length && /[A-Za-z0-9.-]/.test(text.charAt(end))) end += 1;
    while (end > at + 1 && text.charAt(end - 1) === ".") end -= 1;
    const domain = text.slice(at + 1, end);
    const dot = domain.lastIndexOf(".");
    if (start === at || dot < 0 || domain.startsWith(".") || !/^[A-Za-z]{2,}$/.test(domain.slice(dot + 1))) continue;
    out.push(text.slice(copied, start), "[REDACTED_EMAIL]");
    copied = end;
    hits += 1;
  }
  out.push(text.slice(copied));
  return { text: out.join(""), hits };
}

/** The home folder of a person: /Users/name, /home/name and C:\Users\name. */
function scrubHomePaths(text: string): Scrubbed {
  let hits = 0;
  const home = /(?:\/Users\/|\/home\/|[A-Za-z]:(?:\\Users\\|\/Users\/))[^ \t\n\f\r/\\"'\x60<>)\]},;:]+/g;
  const scrubbed = text.replace(home, () => {
    hits += 1;
    return "[REDACTED_PATH]";
  });
  return { text: scrubbed, hits };
}

/** The text without secrets, link parameters, identifiers, emails and home paths, in the order of the host. */
export function cleanReportText(text: string): CleanReportText {
  const secret = redactSecretText(text);
  const urls = scrubUrls(secret);
  const ids = scrubIdentifiers(urls.text);
  const emails = scrubEmails(ids.text);
  const paths = scrubHomePaths(emails.text);
  return {
    text: paths.text,
    secrets: secret.split(SECRET).length - 1,
    urls: urls.hits,
    identifiers: ids.replaced,
    emails: emails.hits,
    paths: paths.hits,
  };
}
