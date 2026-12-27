// Replaces device ids, network addresses, and chat and person ids in a text that leaves the app without passing the host.
// The Rust version is crates/goat2-secret-redaction/src/identifiers.rs; both answer the cases of its tests/fixtures/identifiers.json.
// The host does more for a whole report: it remembers each value and finds its short forms.

type Kind = "DEVICE" | "IP" | "MAC" | "CHAT" | "PERSON";

const LABELLED =
  /([A-Za-z][A-Za-z0-9_-]{1,40})(["']?[ \t]{0,4}[=:][ \t]{0,4}["']?)([^\s"'\\,;()[\]{}<>]+)/g;
const COUNTED = /\b(chat|person|user|sender|channel|telegram|discord)( )(-?[0-9]{5,20})(?![A-Za-z0-9_])/gi;
const JID =
  /(?<![A-Za-z0-9_])[0-9]{5,20}(?:[-:.][0-9]{1,20}){0,2}@(?:s\.whatsapp\.net|c\.us|g\.us|lid|broadcast|newsletter)(?![A-Za-z0-9_])/gi;
const UDID =
  /(?<![A-Za-z0-9_-])(?:[0-9A-Fa-f]{8}-[0-9A-Fa-f]{16}|[0-9A-Fa-f]{40}|bridge-[0-9A-Fa-f]{16})(?![A-Za-z0-9_-])/g;
const UUID = /(?<![A-Za-z0-9_-])[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}(?![A-Za-z0-9_])/g;
const DEVICE_WORD = /\b(?:devices?|simulator|sim|udid|iphone|ipad|phone)[^A-Za-z0-9]+$/i;
const MAC =
  /(?<![A-Za-z0-9_:-])(?:[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5}|[0-9A-Fa-f]{2}(?:-[0-9A-Fa-f]{2}){5}|[0-9A-Fa-f]{12})(?![A-Za-z0-9_:-])/g;
const IPV6 = /(\[?)(?<![A-Za-z0-9_:])([0-9A-Fa-f]*:[0-9A-Fa-f]*:[0-9A-Fa-f:]*)(%[A-Za-z0-9_.~-]+)?(\]?)(?![A-Za-z0-9_])/g;
const IPV4 = /(?<![A-Za-z0-9_.])[0-9]{1,3}(?:\.[0-9]{1,3}){3}(?![A-Za-z0-9_]|\.[0-9])/g;
const CHAT = /(?<![A-Za-z0-9_./+=-])(?:[CDGTUW][A-Z0-9]{8,11}|-100[0-9]{9,11}|[0-9]{17,20})(?![A-Za-z0-9_])/g;
const PHONE = /(?<![A-Za-z0-9_])\+[1-9][0-9]{7,14}(?![A-Za-z0-9_])/g;

const NO_VALUE = new Set(
  "null none some nil unknown true false local auto default missing invalid is was not and or must required empty".split(
    " ",
  ),
);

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
  if (/^(?:chat|channel|conversation|telegram|tg|discord|slack|whatsapp|signal)$/.test(plain)) {
    return { kind: "CHAT", certain: false };
  }
  return /^(?:person|user|sender)$/.test(plain) ? { kind: "PERSON", certain: false } : null;
}

/** Without the punctuation that ends a clause. */
function withoutEnd(value: string): string {
  let end = value.length;
  while (end > 0 && ":.!?".includes(value.charAt(end - 1))) end -= 1;
  return value.slice(0, end);
}

function digits(value: string): number {
  return value.replace(/[^0-9]/g, "").length;
}

function looksLikeId(kind: Kind, value: string): boolean {
  if (kind !== "DEVICE") return digits(value) >= 5;
  return value.length >= 8 && digits(value) >= 3 && !value.startsWith("emulator-");
}

function isIpv6(text: string): boolean {
  const halves = text.split("::");
  if (halves.length > 2) return false;
  const groups = halves.flatMap((half) => (half === "" ? [] : half.split(":")));
  if (!groups.every((group) => /^[0-9A-Fa-f]{1,4}$/.test(group))) return false;
  return halves.length === 2 ? groups.length <= 7 : groups.length === 8;
}

/** Replaces every identifier in "text" by a numbered marker, and says how many it replaced. */
export function scrubIdentifiers(text: string): { readonly text: string; readonly replaced: number } {
  const numbers = new Map<string, number>();
  const last = new Map<Kind, number>();
  let replaced = 0;
  const marker = (kind: Kind, value: string): string => {
    const plain = value.toLowerCase();
    const key = kind + " " + (kind === "DEVICE" || kind === "MAC" ? plain.replace(/[-:]/g, "") : plain);
    const number = numbers.get(key) ?? (last.get(kind) ?? 0) + 1;
    if (!numbers.has(key)) {
      numbers.set(key, number);
      last.set(kind, number);
    }
    replaced += 1;
    return "[" + kind + "_" + number + "]";
  };
  const out = text
    .replace(LABELLED, (whole: string, name: string, separator: string, given: string) => {
      const field = named(name);
      const value = withoutEnd(given);
      if (!field || value === "" || given.includes("://")) return whole;
      const isId = field.certain ? !NO_VALUE.has(value.toLowerCase()) : looksLikeId(field.kind, value);
      return isId ? name + separator + marker(field.kind, value) + given.slice(value.length) : whole;
    })
    .replace(COUNTED, (whole: string, name: string, separator: string, value: string) => {
      const field = named(name);
      return field ? name + separator + marker(field.kind, value) : whole;
    })
    .replace(JID, (value) => marker("CHAT", value))
    .replace(UDID, (value) => marker("DEVICE", value))
    .replace(UUID, (value: string, at: number, all: string) =>
      value === value.toUpperCase() || DEVICE_WORD.test(all.slice(Math.max(0, at - 24), at))
        ? marker("DEVICE", value)
        : value,
    )
    .replace(MAC, (value) =>
      value.length === 12 && (digits(value) === 12 || digits(value) === 0) ? value : marker("MAC", value),
    )
    .replace(IPV6, (whole: string, open: string, run: string, zone: string | undefined, close: string) => {
      const value = /[^:]:$/.test(run) ? run.slice(0, -1) : run;
      const real =
        open !== "" || zone !== undefined || /[0-9]/.test(value) || value.replace("::", "").includes(":");
      if (!real || !isIpv6(value) || value === "::1" || value === "::") return whole;
      return marker("IP", value) + run.slice(value.length) + (open === "" ? close : "");
    })
    .replace(IPV4, (value) => {
      const parts = value.split(".").map(Number);
      const own = parts[0] === 127 || value === "0.0.0.0";
      return own || parts.some((part) => part > 255) ? value : marker("IP", value);
    })
    .replace(CHAT, (value) => (/^[A-Z]/.test(value) && digits(value) < 2 ? value : marker("CHAT", value)))
    .replace(PHONE, (value) => marker("PERSON", value));
  return { text: out, replaced };
}
