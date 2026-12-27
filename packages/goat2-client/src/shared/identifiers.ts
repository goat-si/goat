// Replaces device ids, network addresses, and chat and person ids in a text that leaves the app without passing the host.
// The Rust version is crates/goat2-secret-redaction/src/identifiers.rs, which has the same steps in the same order. Both answer
// the cases of its tests/fixtures/identifiers.json.

type Kind = "DEVICE" | "IP" | "MAC" | "CHAT" | "PERSON";

/** Shortest value that is looked for again where nothing announces it, and the same for the name of a person or chat. */
const MIN_KNOWN = 5;
const MIN_NAME = 3;
/** Shortest start or end of a device id that counts as its short form, and the same next to an ellipsis. */
const MIN_SHORT = 6;
const MIN_ELIDED = 4;
const MAX_SHORTENED = 64;
/** Most groups looked at in one run of colons. */
const MAX_GROUPS = 24;

const LABELLED =
  /([A-Za-z][A-Za-z0-9_-]{1,40})(\\?["']?[ \t]{0,4}[=:][ \t]{0,4}(?:Some\()?\\?["']?)([^\s"'\\,;()[\]{}<>]+)/g;
const COUNTED = /\b(chat|person|user|sender|channel|telegram|discord)( )(-?[0-9]{5,20})/gi;
const JID =
  /(?<![0-9])[0-9]{5,20}(?:[-:.][0-9]{1,20}){0,2}@(?:s\.whatsapp\.net|c\.us|g\.us|lid|broadcast|newsletter)/gi;
const UDID = /[0-9A-Fa-f]{8}-[0-9A-Fa-f]{16}|[0-9A-Fa-f]{40}|bridge-[0-9A-Fa-f]{16}/g;
const UUID = /[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}/g;
const MAC =
  /[0-9A-Fa-f]{1,2}(?::[0-9A-Fa-f]{1,2}){5}|[0-9A-Fa-f]{2}(?:-[0-9A-Fa-f]{2}){5}|[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}\.[0-9A-Fa-f]{4}|[0-9A-Fa-f]{12}/g;
const IPV6 = /(?<![0-9A-Fa-f])([0-9A-Fa-f]*:[0-9A-Fa-f]*:[0-9A-Fa-f:.]*)(%[A-Za-z0-9_.~-]+)?/g;
const IPV4 = /[0-9]{1,3}(?:\.[0-9]{1,3}){3}/g;
const CHAT = /[CDGTUW][A-Z0-9]{8,11}|-100[0-9]{9,11}|[0-9]{17,20}/g;
const PHONE = /\+[1-9][0-9]{7,14}/g;
const SHORT = /(…|\.\.\.)?([0-9A-Za-z]+(?:[-_][0-9A-Za-z]+)*)(…|\.\.\.)?/g;

const NO_VALUE = words(
  "null none some nil unknown true false local auto default missing invalid is was not and or must required empty",
);
const COMMON_NAMES = words(
  "admin agent app bot discord error general goat group guest host imessage main nightly owner person phone root self signal slack stable system telegram test user web whatsapp",
);
const DEVICE_WORDS = words("device devices simulator sim udid iphone ipad phone");
const REVISION_WORDS = words("commit sha rev revision build version digest hash head base tree blob");

function words(list: string): ReadonlySet<string> {
  return new Set(list.split(" "));
}

/** The kind of value a field of this name holds. "certain" when the name alone decides. */
function named(name: string): { readonly kind: Kind; readonly certain: boolean } | null {
  const plain = name.replace(/[_-]/g, "").toLowerCase();
  if (/^(?:deviceid|deviceserial|serial|serialnumber|ecid|imei|hardwareuuid)$|udid$/.test(plain)) {
    return { kind: "DEVICE", certain: true };
  }
  if (/^(?:conversationid|guildid|teamid|roomid|groupid|topicid|jid)$|(?:chatid|channelid)$/.test(plain)) {
    return { kind: "CHAT", certain: true };
  }
  if (/^(?:personid|senderid|memberid|authorid|contactid|phonenumber)$|userid$/.test(plain)) {
    return { kind: "PERSON", certain: true };
  }
  if (/^(?:device|phone|simulator)$/.test(plain)) return { kind: "DEVICE", certain: false };
  if (/^(?:mac|macaddr|macaddress|bssid|hwaddr)$/.test(plain)) return { kind: "MAC", certain: false };
  if (/^(?:chat|channel|conversation|telegram|tg|discord|slack|whatsapp|signal)$/.test(plain)) {
    return { kind: "CHAT", certain: false };
  }
  return /^(?:person|user|sender)$/.test(plain) ? { kind: "PERSON", certain: false } : null;
}

/** Without the characters of "set" at its end. */
function withoutEnd(value: string, set: string): string {
  let end = value.length;
  while (end > 0 && set.includes(value.charAt(end - 1))) end -= 1;
  return value.slice(0, end);
}

function digits(value: string): number {
  return value.replace(/[^0-9]/g, "").length;
}

function looksLikeId(kind: Kind, value: string): boolean {
  if (kind === "DEVICE") return value.length >= 8 && digits(value) >= 3 && !value.startsWith("emulator-");
  if (kind === "MAC") return /^[0-9A-Fa-f:.-]+$/.test(value) && value.replace(/[:.-]/g, "").length === 12;
  return digits(value) >= 5;
}

function isWord(char: string | undefined): boolean {
  return char !== undefined && /[\p{L}\p{N}_]/u.test(char);
}

/** Whether a value may begin here: after no letter or digit, or after an escaped line break of a quoted text. */
function begins(before: string): boolean {
  return /\\[nrt]$/.test(before.slice(-2)) || !isWord(Array.from(before.slice(-2)).pop());
}

function ends(after: string): boolean {
  return !isWord(Array.from(after.slice(0, 2))[0]);
}

/** The word before a value, without the separator between them. */
function wordBefore(before: string): string {
  const found = before.slice(-64).match(/[A-Za-z0-9]+/g);
  return (found?.[found.length - 1] ?? "").toLowerCase();
}

function parseIpv4(text: string): readonly number[] | null {
  const parts = text.split(".");
  if (parts.length !== 4 || !parts.every((part) => /^[0-9]{1,3}$/.test(part) && Number(part) <= 255)) return null;
  return parts.map(Number);
}

/** The eight groups of an IPv6 address, whose last two can be written as an IPv4 address. */
function parseIpv6(text: string): readonly number[] | null {
  const lastColon = text.lastIndexOf(":");
  let plain = text;
  if (text.includes(".")) {
    const tail = text.slice(lastColon + 1);
    const v4 = parseIpv4(tail);
    if (lastColon < 0 || !v4 || tail.split(".").some((part) => part.length > 1 && part.startsWith("0"))) return null;
    const [a = 0, b = 0, c = 0, d = 0] = v4;
    plain = text.slice(0, lastColon + 1) + (a * 256 + b).toString(16) + ":" + (c * 256 + d).toString(16);
  }
  const halves = plain.split("::");
  if (halves.length > 2) return null;
  const [head = [], tail = []] = halves.map((half) => (half === "" ? [] : half.split(":")));
  const given = head.length + tail.length;
  if (![...head, ...tail].every((group) => /^[0-9A-Fa-f]{1,4}$/.test(group))) return null;
  if (halves.length === 2 ? given > 7 : given !== 8) return null;
  return [...head, ...new Array<string>(8 - given).fill("0"), ...tail].map((group) => parseInt(group, 16));
}

/** Loopback and "any" addresses say nothing about a network. */
function namesThisMachine(address: readonly number[]): boolean {
  const lead = address.slice(0, 5).every((group) => group === 0);
  const [sixth = 0, seventh = 0, eighth = 0] = address.slice(5);
  if (lead && sixth === 0 && seventh === 0 && eighth <= 1) return true;
  return lead && sixth === 0xffff && (seventh >> 8 === 127 || (seventh === 0 && eighth === 0));
}

/** Where the IPv6 address in a run of hex digits, colons and dots starts and ends. "expected" says that one belongs here. */
function ipv6In(run: string, expected: boolean): readonly [number, number] | null {
  const holds = (start: number, end: number): boolean => {
    const text = run.slice(start, end);
    // Paths in code ("a::b") are valid addresses too. They have no single colon and seldom a digit.
    const real = expected || text.replace("::", "").includes(":") || /[0-9]/.test(text);
    return real && parseIpv6(text) !== null;
  };
  const colons: number[] = [];
  for (let at = 0; at < run.length && colons.length < MAX_GROUPS; at += 1) if (run.charAt(at) === ":") colons.push(at);
  const trimmed = withoutEnd(run, ".").length;
  const finishes = [trimmed, ...colons.filter((at) => at < trimmed).reverse()];
  if (!run.includes("::")) {
    // Eight groups and nothing else, but for a port or a last colon. A longer run is a fingerprint.
    const last = finishes[1];
    if (last === undefined) return null;
    if (holds(0, trimmed)) return [0, trimmed];
    return colons.length === 8 && holds(0, last) ? [0, last] : null;
  }
  for (const start of [0, ...colons.map((at) => at + 1), ...colons]) {
    for (const end of finishes) if (end > start && holds(start, end)) return [start, end];
  }
  return null;
}

function isMac(value: string, before: string, after: string): boolean {
  // Part of a longer run: a fingerprint, an address or a time.
  if (/[:-]$/.test(before.slice(-1)) || /^[:-][0-9A-Fa-f]/.test(after.slice(0, 2))) return false;
  const hex = value.replace(/[:.-]/g, "").toLowerCase();
  if (/^(?:0+|f+)$/.test(hex)) return false;
  const letters = /[a-f]/.test(hex);
  if (value.includes(".")) return letters && !before.endsWith(".") && !after.startsWith(".");
  if (/[:-]/.test(value)) return true;
  // Twelve hex digits are also how commits and builds are written.
  return (
    letters &&
    /[0-9]/.test(hex) &&
    !REVISION_WORDS.has(wordBefore(before)) &&
    !/[-./+=:@]/.test(before.slice(-1)) &&
    ends(after)
  );
}

type Replace = (groups: ReadonlyArray<string | undefined>, before: string, after: string) => string | null;

/** Runs "replace" on each match with the text before and after it. Null keeps the match. */
function each(text: string, regex: RegExp, replace: Replace): string {
  const out: string[] = [];
  let copied = 0;
  for (const found of text.matchAll(regex)) {
    const end = found.index + found[0].length;
    const next = replace(found, text.slice(0, found.index), text.slice(end));
    if (next === null) continue;
    out.push(text.slice(copied, found.index), next);
    copied = end;
  }
  out.push(text.slice(copied));
  return out.join("");
}

/** "[[IP_1]]:443" and "[[IP_1]: refused" as "[IP_1]:443" and "[IP_1]: refused". */
function unwrapBrackets(text: string): string {
  return text.replace(/\[(\[(?:IP|MAC)_[0-9]+\])\]?/g, "$1");
}

class Pseudonyms {
  replaced = 0;
  private readonly numbers = new Map<string, number>();
  private readonly last = new Map<Kind, number>();
  private readonly known = new Map<string, Kind>();
  private readonly devices: string[] = [];

  private numbered(kind: Kind, key: string): string {
    this.replaced += 1;
    const id = kind + " " + key;
    let number = this.numbers.get(id);
    if (number === undefined) {
      number = (this.last.get(kind) ?? 0) + 1;
      this.numbers.set(id, number);
      this.last.set(kind, number);
    }
    return "[" + kind + "_" + number + "]";
  }

  private marker(kind: Kind, value: string): string {
    const plain = value.toLowerCase();
    const bare = plain.replace(/-/g, "");
    const name = (kind === "CHAT" || kind === "PERSON") && value.length >= MIN_NAME && !COMMON_NAMES.has(plain);
    if (name || (value.length >= MIN_KNOWN && /[0-9]/.test(value))) {
      if (!this.known.has(plain)) this.known.set(plain, kind);
      const shortened = kind === "DEVICE" && bare.length >= 2 * MIN_SHORT && this.devices.length < MAX_SHORTENED;
      if (shortened && !this.devices.includes(bare)) this.devices.push(bare);
    }
    // One device written with and without dashes, or one MAC address in three styles, is one thing.
    return this.numbered(kind, kind === "DEVICE" ? bare : kind === "MAC" ? plain.replace(/[:.-]/g, "") : plain);
  }

  private shaped(
    text: string,
    regex: RegExp,
    kind: Kind,
    holds: (value: string, before: string, after: string) => boolean = () => true,
  ): string {
    return each(text, regex, ([value = ""], before, after) =>
      begins(before) && ends(after) && holds(value, before, after) ? this.marker(kind, value) : null,
    );
  }

  scrub(text: string): string {
    let out = each(text, LABELLED, ([, name = "", separator = "", whole = ""], before) => {
      const field = named(name);
      // "device: chat" of a sentence, "user:password@host", and the colon that ends a clause.
      const value = withoutEnd(whole, ":.!?");
      if (!field || value === "" || !begins(before) || whole.includes("://")) return null;
      const isId = field.certain ? !NO_VALUE.has(value.toLowerCase()) : looksLikeId(field.kind, value);
      return isId ? name + separator + this.marker(field.kind, value) + whole.slice(value.length) : null;
    });
    out = each(out, COUNTED, ([, name = "", separator = "", value = ""], _before, after) => {
      const field = named(name);
      return field && ends(after) ? name + separator + this.marker(field.kind, value) : null;
    });
    out = this.shaped(out, JID, "CHAT");
    out = this.shaped(out, UDID, "DEVICE", (_value, before, after) => !before.endsWith("-") && !after.startsWith("-"));
    out = this.shaped(out, UUID, "DEVICE", (value, before) => {
      const capital = /[A-F]/.test(value) && !/[a-f]/.test(value);
      return !before.endsWith("-") && (capital || DEVICE_WORDS.has(wordBefore(before)));
    });
    out = this.shaped(out, MAC, "MAC", isMac);
    out = each(out, IPV6, ([, run = "", zone = ""], before, after) => {
      const found = ipv6In(run, /[[=/@]$/.test(before.slice(-1)) || zone !== "");
      if (!found) return null;
      const [start, end] = found;
      const tail = run.slice(end);
      const clean = (start > 0 || begins(before)) && (tail !== "" || zone !== "" || ends(after));
      const address = parseIpv6(run.slice(start, end));
      if (!clean || !address || namesThisMachine(address)) return null;
      // The zone names a network interface of this machine and goes with the address.
      return run.slice(0, start) + this.numbered("IP", run.slice(start, end).toLowerCase()) + tail + (tail === "" ? "" : zone);
    });
    out = unwrapBrackets(out);
    out = this.shaped(out, IPV4, "IP", (value, before, after) => {
      const address = parseIpv4(value);
      const own = !address || address[0] === 127 || address.every((part) => part === 0);
      return !own && !before.endsWith(".") && !/^\.[0-9]/.test(after.slice(0, 2));
    });
    out = this.shaped(out, CHAT, "CHAT", (value, before) => {
      const lettered = /^[A-Z]/.test(value);
      const last = before.slice(-1);
      if (!/[-./+=]/.test(last)) return !lettered || digits(value) >= 2;
      return /[/=]/.test(last) && lettered && digits(value) >= 2;
    });
    out = this.shaped(out, PHONE, "PERSON");
    return this.knownAgain(out);
  }

  /** Values that were found before, and the short forms of device ids. */
  private knownAgain(text: string): string {
    if (this.known.size === 0) return text;
    return each(text, SHORT, ([, lead = "", value = "", tail = ""], before, after) => {
      // Not the inside of a marker.
      if (before.endsWith("[") && after.startsWith("]")) return null;
      const plain = value.toLowerCase();
      const kind = this.known.get(plain);
      if (kind) return lead + this.marker(kind, value) + tail;
      const bare = plain.replace(/-/g, "");
      if (bare.length < (lead || tail ? MIN_ELIDED : MIN_SHORT) || !/[0-9]/.test(bare)) return null;
      const device = this.devices.find((id) => id.startsWith(bare) || id.endsWith(bare));
      return device === undefined ? null : lead + this.numbered("DEVICE", device) + tail;
    });
  }
}

/** Replaces every identifier in "text" by a numbered marker, and says how many it replaced. */
export function scrubIdentifiers(text: string): { readonly text: string; readonly replaced: number } {
  const ids = new Pseudonyms();
  // Once to learn, so a short form that comes before the whole id is found too.
  ids.scrub(text);
  ids.replaced = 0;
  const scrubbed = ids.scrub(text);
  return { text: scrubbed, replaced: ids.replaced };
}
