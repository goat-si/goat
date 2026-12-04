import { mapRoomProse } from "@goat/contracts";
type Provider = { handle: string; label: string };

/** Users type display names. The saved message and dispatcher keep the stable instance address. */
export function roomAddresses(
  providers: readonly Provider[],
  members: readonly { handle: string }[] = [],
) {
  const names = new Map<string, string>();
  for (const p of [...providers, ...members]) {
    if (names.has(p.handle)) continue;
    const label = "label" in p && typeof p.label === "string" ? p.label.trim() : "";
    const candidate = label || p.handle.replace(/^acpRegistry_/, "").replaceAll("_", " ");
    names.set(p.handle, /^[\p{L}\p{N}][\p{L}\p{N} _-]*$/u.test(candidate) ? candidate : p.handle);
  }
  const display = new Map<string, string>();
  for (const [id, name] of names) {
    const ambiguous = [...names].some(
      ([other, label]) =>
        other !== id && [other, label].some((s) => s.toLowerCase() === name.toLowerCase()),
    );
    display.set(id, ambiguous ? id : name);
  }
  const aliases = new Map<string, string>();
  for (const [id, name] of display) {
    aliases.set(id, id);
    aliases.set(name, id);
  }
  const tokens = [...aliases.keys()].sort((a, b) => b.length - a.length);
  const escaped = tokens.map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const pattern = new RegExp(
    "(^|[^a-zA-Z0-9_.@+-])@(" + escaped.join("|") + ")(?![a-zA-Z0-9_-])",
    "giu",
  );
  const convert = (text: string, forDisplay: boolean) =>
    tokens.length === 0
      ? text
      : mapRoomProse(text, (prose) =>
          prose.replace(pattern, (original: string, prefix: string, token: string) => {
            const exact = aliases.get(token);
            const matching = exact
              ? [exact]
              : [
                  ...new Set(
                    tokens
                      .filter((s) => s.toLowerCase() === token.toLowerCase())
                      .map((s) => aliases.get(s)),
                  ),
                ];
            if (matching.length !== 1) return original;
            const handle = matching[0];
            if (handle === undefined) return original;
            return prefix + "@" + (forDisplay ? (display.get(handle) ?? handle) : handle);
          }),
        );
  return {
    name: (id: string) => display.get(id) ?? id,
    encode: (text: string) => convert(text, false),
    format: (text: string) => convert(text, true),
  };
}
