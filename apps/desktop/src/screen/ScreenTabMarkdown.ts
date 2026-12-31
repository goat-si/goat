// The text of a page as read_page returns it: Markdown or plain, one row for each line, table and code block. The direct
// browser engine renders the same page the same way (crates/goat2-host-screen redact_observe.rs).
import type { ObservedElement } from "../preview/automation/Observation.ts";
import type { ReadFlow } from "../preview/automation/observationFlow.ts";

type Part = "row" | "table" | "pre" | "block" | "link";
interface PageRow {
  readonly frame: string;
  readonly body: string;
  readonly lead: string;
  heading: number | undefined;
  isLink: boolean;
  href: string | undefined;
}

const oneSpaced = (text: string): string => text.split(/\s+/).filter((word) => word !== "").join(" ");
const wordsOf = (el: ObservedElement): string => (el.text?.trim() ? el.text : el.role !== "text" ? (el.name ?? "") : "");
const share = (a: ObservedElement, b: ObservedElement, part: keyof ReadFlow): boolean =>
  a.flow?.[part] !== undefined && a.flow[part] === b.flow?.[part] && a.frameId === b.frameId;

function runs<T>(items: ReadonlyArray<T>, belongs: (before: T, next: T) => boolean): T[][] {
  const out: T[][] = [];
  items.forEach((item, at) => {
    if (at > 0 && belongs(items[at - 1] as T, item)) out.at(-1)?.push(item);
    else out.push([item]);
  });
  return out;
}

/** The texts of one line in a row, each link around its own words. */
function inlineText(line: ReadonlyArray<ObservedElement>, markdown: boolean): string {
  const out: string[] = []; let last = "";
  for (const run of runs(line, (a, b) => share(a, b, "link"))) {
    const words = run.map((el) => (el.flow?.gap || el.text === undefined ? " " : "") + (el.text ?? wordsOf(el) + " ")).join("");
    const label = oneSpaced(words);
    const href = run[0]?.href;
    const link = href === undefined ? "" : href + "\n" + label;
    // A card links its picture and its title to the same page.
    if (link !== "" && link === last) out.push(" ");
    else if (href !== undefined && markdown && label !== "") out.push(/^\s/.test(words) ? " " : "", "[" + label + "](" + href + ")", /\s$/.test(words) ? " " : "");
    else out.push(words);
    last = link;
  }
  return oneSpaced(out.join(""));
}

function codeBlock(code: ReadonlyArray<ObservedElement>, markdown: boolean): string {
  const lines = runs(code, (a, b) => share(a, b, "block")).map((line) => line.map((el) => el.text ?? "").join(""));
  const text = lines.join("\n").replace(/^\n+|\n+$/g, "");
  if (!markdown || text.trim() === "") return text;
  const fence = "`".repeat(Math.max(2, ...[...text.matchAll(/`+/g)].map((ticks) => ticks[0].length)) + 1);
  return fence + "\n" + text + "\n" + fence;
}

function tableText(cells: ReadonlyArray<ObservedElement>, markdown: boolean): string {
  const rows = runs(cells, (a, b) => share(a, b, "row")).map((row) => {
    const texts: string[] = [];
    for (const run of runs(row, (a, b) => share(a, b, "block") && a.flow?.col === b.flow?.col)) {
      // What is further right goes into the last column.
      const col = Math.min(run[0]?.flow?.col ?? 0, 255);
      texts[col] = oneSpaced((texts[col] ?? "") + " " + inlineText(run, markdown));
    }
    return texts;
  });
  const width = Math.max(...rows.map((row) => row.length));
  const filled = rows.map((row) => Array.from({ length: width }, (_, col) => row[col] ?? ""));
  if (!markdown) return filled.map((row) => row.join("\t")).join("\n");
  const lines = filled.map((row) => "| " + row.map((cell) => cell.replaceAll("|", "\\|")).join(" | ") + " |");
  return [lines[0], "|" + " --- |".repeat(width), ...lines.slice(1)].join("\n");
}

function rowOf(run: ReadonlyArray<ObservedElement>, markdown: boolean, items: Set<string>): PageRow {
  const first = run[0] as ObservedElement;
  const { flow, level, href, frameId: frame } = first;
  const heading = level ?? (first.role === "heading" ? 2 : undefined);
  const row = { frame, lead: "", heading: undefined, isLink: false, href: undefined };
  if (!flow) {
    const isLink = first.role === "link";
    return { ...row, body: wordsOf(first).trim(), heading, isLink, href: isLink ? href || undefined : undefined };
  }
  if (flow.row !== undefined) return { ...row, body: tableText(run, markdown) };
  if (flow.pre !== undefined) return { ...row, body: codeBlock(run, markdown) };
  // A line that is one link stays apart from its address, so that a repeated title is recognised.
  const isLink = href !== undefined && run.every((el) => share(first, el, "link"));
  let depth = Math.min(flow.depth ?? 0, 32);
  let mark = "";
  if (flow.item !== undefined && !items.has(frame + ":" + flow.item)) {
    items.add(frame + ":" + flow.item);
    depth -= 1;
    mark = flow.ordinal === undefined ? "- " : flow.ordinal + ". ";
  }
  return { ...row, body: inlineText(run, markdown && !isLink), lead: "  ".repeat(Math.max(0, depth)) + mark, heading, isLink, href: isLink ? href : undefined };
}

/** Whether the next row only repeats this one: a heading that is a link comes as both, one inside the other. */
function absorbs(row: PageRow, next: PageRow): boolean {
  const titled = (each: PageRow) => each.heading !== undefined || each.isLink;
  if (row.body !== next.body || row.frame !== next.frame || !titled(row) || !titled(next)) return false;
  if (row.isLink && next.isLink && row.href !== next.href) return false;
  row.heading ??= next.heading;
  row.isLink ||= next.isLink;
  row.href ??= next.href;
  return true;
}

export function renderPage(elements: ReadonlyArray<ObservedElement>, format: "markdown" | "text"): string {
  const markdown = format === "markdown";
  const kindOf = ({ flow }: ObservedElement): Part | undefined =>
    flow && (flow.row !== undefined ? "row" : flow.pre !== undefined ? "pre" : "block");
  const whole = { row: "table", pre: "pre", block: "block", table: "table", link: "link" } as const;
  const items = new Set<string>();
  const rows: PageRow[] = [];
  for (const run of runs(elements.filter((el) => el.omitted === undefined), (a, b) => {
    const kind = kindOf(a);
    return kind !== undefined && kind === kindOf(b) && share(a, b, whole[kind]);
  })) {
    const row = rowOf(run, markdown, items);
    const last = rows.at(-1);
    if (row.body.trim() !== "" && !(last && absorbs(last, row))) rows.push(row);
  }
  return rows.map(({ body, lead, heading, href }) => {
    if (!markdown) return body;
    const label = href === undefined ? body : "[" + body + "](" + href + ")";
    return lead + (heading === undefined ? "" : "#".repeat(Math.min(6, Math.max(1, heading))) + " ") + label;
  }).join("\n");
}
