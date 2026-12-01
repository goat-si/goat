// Tolerant YAML subset for SKILL.md frontmatter. v1 parsed it with the `yaml` package
// (provider-cursor/src/server/skills.ts:10,92-97 @916b5ccc1b2); the helper has no YAML dependency,
// so this reads the forms skill files use: top-level `key: value` scalars (plain, quoted, `|` / `>`
// blocks, indented continuation lines), one nested map level (`metadata:` + indented keys), block
// (`- x`) and flow (`[a, b]`) sequences of scalars. Plain scalars take YAML 1.2 core types. A flow map
// is kept as its text. What YAML rejects (a key line that is not `key: value`, `a: b: c`, bad
// indentation, a tab indent) returns undefined, as v1's parse error did (skills.ts:96).

type YamlValue = string | number | boolean | null | YamlValue[] | { [key: string]: YamlValue };

class YamlSubsetError extends Error {}

const KEY_LINE = /^([^\s:#'"\-[\]{}][^:]*?)\s*:(?:\s+(.*))?$/;
const indentOf = (line: string) => {
  const match = /^[ \t]*/.exec(line)?.[0] ?? "";
  if (match.includes("\t")) throw new YamlSubsetError();
  return match.length;
};
const blank = (line: string) => line.trim() === "" || line.trim().startsWith("#");

function stripComment(text: string): string {
  const index = text.search(/\s#/);
  return (index === -1 ? text : text.slice(0, index)).trim();
}

function scalar(raw: string): YamlValue {
  const text = raw.trim();
  if (text.startsWith('"')) {
    const end = text.lastIndexOf('"');
    if (end === 0 || stripComment(text.slice(end + 1)) !== "") throw new YamlSubsetError();
    try { return JSON.parse(text.slice(0, end + 1)) as string; } catch { throw new YamlSubsetError(); }
  }
  if (text.startsWith("'")) {
    const end = text.lastIndexOf("'");
    if (end === 0 || stripComment(text.slice(end + 1)) !== "") throw new YamlSubsetError();
    return text.slice(1, end).replaceAll("''", "'");
  }
  const plain = stripComment(text);
  if (plain.startsWith("[")) {
    if (!plain.endsWith("]")) throw new YamlSubsetError();
    const inner = plain.slice(1, -1).trim();
    return inner === "" ? [] : inner.split(",").map((item) => scalar(item));
  }
  if (plain.startsWith("{")) return plain;
  if (/:\s/.test(plain) || plain.endsWith(":")) throw new YamlSubsetError();
  if (/^(?:true|True|TRUE)$/.test(plain)) return true;
  if (/^(?:false|False|FALSE)$/.test(plain)) return false;
  if (plain === "" || /^(?:null|Null|NULL|~)$/.test(plain)) return null;
  if (/^[-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?$/.test(plain) || /^0x[0-9a-fA-F]+$/.test(plain)) return Number(plain);
  return plain;
}

/** A line by index; callers stay below lines.length, so the empty fallback is never read. */
function lineAt(lines: ReadonlyArray<string>, index: number): string {
  return lines[index] ?? "";
}

function nextContent(lines: ReadonlyArray<string>, from: number): number {
  let index = from;
  while (index < lines.length && blank(lineAt(lines, index))) index += 1;
  return index;
}

function blockScalar(header: string, lines: ReadonlyArray<string>, from: number, parentIndent: number): [string, number] {
  const style = header[0];
  const chomp = header.includes("-") ? "strip" : header.includes("+") ? "keep" : "clip";
  const body: string[] = [];
  let index = from;
  let indent: number | undefined;
  for (; index < lines.length; index += 1) {
    const line = lineAt(lines, index);
    if (line.trim() === "") { body.push(""); continue; }
    const current = indentOf(line);
    if (current <= parentIndent) break;
    indent ??= current;
    if (current < indent) break;
    body.push(line.slice(indent));
  }
  while (body.at(-1) === "") body.pop();
  let text = style === "|"
    ? body.join("\n")
    : body.reduce((joined, line, position) => position === 0 ? line : line === "" ? `${joined}\n` : joined.endsWith("\n") ? joined + line : `${joined} ${line}`, "");
  text = text.replace(/\n+$/, "");
  return [chomp === "strip" || text === "" ? text : `${text}\n`, index];
}

function sequence(lines: ReadonlyArray<string>, from: number, indent: number): [YamlValue[], number] {
  const items: YamlValue[] = [];
  let index = nextContent(lines, from);
  while (index < lines.length && indentOf(lineAt(lines, index)) === indent && /^-(?:\s|$)/.test(lineAt(lines, index).trim())) {
    const item = lineAt(lines, index).trim().slice(1).trim();
    if (item === "") throw new YamlSubsetError();
    items.push(scalar(item));
    index = nextContent(lines, index + 1);
  }
  return [items, index];
}

function mapping(lines: ReadonlyArray<string>, from: number, indent: number): [{ [key: string]: YamlValue }, number] {
  const map: { [key: string]: YamlValue } = {};
  let index = nextContent(lines, from);
  while (index < lines.length) {
    const line = lineAt(lines, index);
    const current = indentOf(line);
    if (current < indent) break;
    if (current > indent) throw new YamlSubsetError();
    const match = KEY_LINE.exec(line.slice(current));
    if (!match) throw new YamlSubsetError();
    const key = match[1] ?? "";
    const rest = (match[2] ?? "").trim();
    index += 1;
    if (stripComment(rest) === "") {
      const next = nextContent(lines, index);
      const nextLine = lines[next];
      if (nextLine !== undefined && /^-(?:\s|$)/.test(nextLine.trim()) && indentOf(nextLine) >= indent) {
        [map[key], index] = sequence(lines, next, indentOf(nextLine));
      } else if (nextLine !== undefined && indentOf(nextLine) > indent) {
        [map[key], index] = mapping(lines, next, indentOf(nextLine));
      } else {
        map[key] = null;
      }
    } else if (/^[|>][+-]?\d?\s*(?:#.*)?$/.test(rest)) {
      [map[key], index] = blockScalar(rest, lines, index, indent);
    } else {
      // Plain or quoted scalars may continue on more-indented lines, folded with spaces.
      let text = rest;
      let next = index;
      while (next < lines.length && (lineAt(lines, next).trim() === "" || indentOf(lineAt(lines, next)) > indent)) {
        if (lineAt(lines, next).trim() !== "") text += ` ${lineAt(lines, next).trim()}`;
        next += 1;
      }
      index = next;
      map[key] = scalar(text);
    }
    index = nextContent(lines, index);
  }
  return [map, index];
}

/** The frontmatter document as an object, or undefined where v1's YAML parse failed or was not an object. */
export function parseYamlSubset(source: string): Record<string, unknown> | undefined {
  const lines = source.split(/\r?\n/);
  try {
    const start = nextContent(lines, 0);
    if (start >= lines.length) return undefined;
    const [map, end] = mapping(lines, start, indentOf(lineAt(lines, start)));
    return end < lines.length ? undefined : map;
  } catch (error) {
    if (error instanceof YamlSubsetError) return undefined;
    throw error;
  }
}
