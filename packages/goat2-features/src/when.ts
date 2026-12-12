// The "when" condition of a slot registration: a closed grammar over the context the slot host passes, so a manifest
// never carries code. "key" holds when the context value is true or a non-empty string, "!key" when it does not, and
// "key=value" when the context value is exactly that string. Keys and values are names: a letter, then letters,
// digits, "_", "." or "-".

export type WhenContext = Readonly<Record<string, string | boolean | null | undefined>>;

export type WhenClause =
  | { readonly kind: "set"; readonly key: string }
  | { readonly kind: "unset"; readonly key: string }
  | { readonly kind: "equals"; readonly key: string; readonly value: string };

const NAME = /^[A-Za-z][A-Za-z0-9_.-]*$/;

/** The clause, or null when the text is not in the grammar. */
export function parseWhen(text: string): WhenClause | null {
  if (text.startsWith("!")) {
    const key = text.slice(1);
    return NAME.test(key) ? { kind: "unset", key } : null;
  }
  const at = text.indexOf("=");
  if (at === -1) return NAME.test(text) ? { kind: "set", key: text } : null;
  const key = text.slice(0, at);
  const value = text.slice(at + 1);
  return NAME.test(key) && NAME.test(value) ? { kind: "equals", key, value } : null;
}

function isSet(value: string | boolean | null | undefined): boolean {
  return value === true || (typeof value === "string" && value.length > 0);
}

/** Whether a registration's condition holds in this context; no condition always holds, an unparsable one never. */
export function whenMatches(when: string | undefined, context: WhenContext): boolean {
  if (when === undefined) return true;
  const clause = parseWhen(when);
  if (clause === null) return false;
  const value = Object.hasOwn(context, clause.key) ? context[clause.key] : undefined;
  switch (clause.kind) {
    case "set":
      return isSet(value);
    case "unset":
      return !isSet(value);
    case "equals":
      return value === clause.value;
  }
}
