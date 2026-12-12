// Shared logic of the wire-budget runner (run.ts) and ratchet (diff.ts): budgets, report rows, the four
// assertions, ceiling headroom and the downward-only ratchet. Pure functions; the scripts do the I/O.

export type Budget = {
  id: number;
  name: string;
  bucket: string;
  ring: string;
  ceilingWire: number;
  ceilingDecoded: number;
  floorRatio: number;
  /** What P14-3 (client_ws.zstd/1) should reach; informational, never enforced here. */
  targetWire?: number;
};

export type BudgetsFile = { schema: number; measuredOn?: string; headroom?: string; scenarios: Budget[] };

export type ReportRow = {
  id: number;
  name: string;
  bucket: string;
  ring: string;
  wire: number;
  decoded: number;
  ratio: number | null;
  frames: number;
  projectedZstd: number;
  integrity: { ok: boolean; what?: string; why?: string };
  path: string;
};

export type Report = { schema: number; source: string; rows: ReportRow[] };

/** The scenarios the fake terminal core cannot run off unix (wire_budget.rs measures them on unix only). */
export const UNIX_ONLY = [24, 25];

/** The four assertions, checked again on the report rows independently of the Rust test, plus coverage. */
export function violations(rows: ReportRow[], budgets: Budget[], platform: string = "linux"): string[] {
  const out: string[] = [];
  const expected = budgets.filter((b) => platform !== "win32" || !UNIX_ONLY.includes(b.id));
  for (const budget of expected) {
    const row = rows.find((r) => r.name === budget.name);
    if (row === undefined) {
      out.push("#" + budget.id + " " + budget.name + ": budgeted but not in the report");
      continue;
    }
    const tag = "#" + row.id + " " + row.name + ": ";
    if (row.id !== budget.id || row.bucket !== budget.bucket || row.ring !== budget.ring) {
      out.push(tag + "budget says #" + budget.id + " " + budget.bucket + " ring " + budget.ring);
    }
    if (row.wire > budget.ceilingWire) out.push(tag + "wire " + row.wire + " B > ceilingWire " + budget.ceilingWire + " B");
    if (row.decoded > budget.ceilingDecoded) out.push(tag + "decoded " + row.decoded + " B > ceilingDecoded " + budget.ceilingDecoded + " B");
    if (row.decoded > 0 && row.wire / row.decoded < budget.floorRatio) {
      out.push(tag + "wire/decoded " + (row.wire / row.decoded).toFixed(4) + " < floorRatio " + budget.floorRatio);
    }
    if (!row.integrity.ok) out.push(tag + "integrity: " + (row.integrity.why ?? "failed"));
  }
  for (const row of rows) {
    if (!budgets.some((b) => b.name === row.name)) out.push("#" + row.id + " " + row.name + ": no budget");
  }
  const ids = rows.map((r) => r.id);
  if (new Set(ids).size !== ids.length) out.push("a scenario id appears twice in the report");
  return out;
}

/** A ceiling 2% (at least 16 B) above a measurement, rounded up to 16 B; 0 stays 0 (a 304 sends nothing). */
export function headroom(measured: number): number {
  if (measured === 0) return 0;
  return Math.ceil((measured + Math.max(16, measured * 0.02)) / 16) * 16;
}

/** Half the per-message zstd ratio, three decimals down: a floor that still holds once frames are compressed,
 *  and catches a payload that shrank to almost nothing (rounded to 0.001 at least). */
export function floorFor(row: ReportRow): number {
  if (row.decoded === 0) return 1;
  const projected = Math.min(row.projectedZstd, row.wire) / row.decoded;
  return Math.max(0.001, Math.floor(projected * 0.5 * 1000) / 1000);
}

/** --tighten: each ceiling moves down to the measurement plus headroom, never up. */
export function tighten(budgets: Budget[], rows: ReportRow[]): { budgets: Budget[]; changes: string[] } {
  const changes: string[] = [];
  const next = budgets.map((b) => {
    const row = rows.find((r) => r.name === b.name);
    if (row === undefined) return b;
    const wire = Math.min(b.ceilingWire, headroom(row.wire));
    const decoded = Math.min(b.ceilingDecoded, headroom(row.decoded));
    if (wire < b.ceilingWire) changes.push(b.name + ": ceilingWire " + b.ceilingWire + " -> " + wire);
    if (decoded < b.ceilingDecoded) changes.push(b.name + ": ceilingDecoded " + b.ceilingDecoded + " -> " + decoded);
    return { ...b, ceilingWire: wire, ceilingDecoded: decoded };
  });
  return { budgets: next, changes };
}

/** --bless: ceilings, floors and targets set from the measurement (up or down). Raising a ceiling needs a
 *  "Wire-Budget-Raise: <scenario>: <reason>" line, which diff.ts checks. targetWire is the post-P14-3 goal: the
 *  same payloads with per-message zstd (the shipped peer codec, http_wire for HTTP bodies), plus headroom. */
export function bless(budgets: Budget[], rows: ReportRow[]): Budget[] {
  return budgets.map((b) => {
    const row = rows.find((r) => r.name === b.name);
    if (row === undefined) return b;
    return {
      ...b,
      ceilingWire: headroom(row.wire),
      ceilingDecoded: headroom(row.decoded),
      floorRatio: floorFor(row),
      targetWire: headroom(Math.min(row.projectedZstd, row.wire)),
    };
  });
}

/** Scenario names a "Wire-Budget-Raise: <scenario>: <reason>" line excuses (the reason is required). */
export function waivers(texts: string[]): Set<string> {
  const out = new Set<string>();
  for (const text of texts) {
    for (const m of text.matchAll(/^\s*Wire-Budget-Raise:\s*([A-Za-z0-9-]+)\s*:\s*\S.*$/gm)) out.add(m[1]);
  }
  return out;
}

/** The downward-only ratchet between the base and head budgets: a raised ceiling, a lowered floor, a removed or
 *  renumbered scenario fails unless a waiver names it. A file new on the base side has nothing to ratchet. */
export function ratchet(base: Budget[] | null, head: Budget[], excused: Set<string>): { problems: string[]; notes: string[] } {
  const problems: string[] = [];
  const notes: string[] = [];
  if (base === null) {
    notes.push("scripts/metrics/wire/budgets.json is new: " + head.length + " scenarios start their ratchet here");
    return { problems, notes };
  }
  const flag = (name: string, text: string) => (excused.has(name) ? notes.push(text + " (Wire-Budget-Raise)") : problems.push(text));
  for (const b of base) {
    const h = head.find((x) => x.name === b.name);
    if (h === undefined) {
      flag(b.name, b.name + ": removed");
      continue;
    }
    if (h.id !== b.id || h.bucket !== b.bucket || h.ring !== b.ring) flag(b.name, b.name + ": moved from #" + b.id + " " + b.bucket + " ring " + b.ring);
    for (const key of ["ceilingWire", "ceilingDecoded"] as const) {
      if (h[key] > b[key]) flag(b.name, b.name + ": " + key + " raised " + b[key] + " -> " + h[key]);
      else if (h[key] < b[key]) notes.push(b.name + ": " + key + " lowered " + b[key] + " -> " + h[key]);
    }
    if (h.floorRatio < b.floorRatio) flag(b.name, b.name + ": floorRatio lowered " + b.floorRatio + " -> " + h.floorRatio);
  }
  for (const h of head) {
    if (!base.some((b) => b.name === h.name)) notes.push(h.name + ": new scenario");
  }
  return { problems, notes };
}

const fmt = (n: number) => n.toLocaleString("en-US");

/** The report as a Markdown table with each row's budget and verdict. */
export function table(rows: ReportRow[], budgets: Budget[]): string {
  const lines = [
    "| # | scenario | ring | frames | wire B | ceiling | decoded B | ceiling | wire/decoded | floor | zstd projection B | integrity |",
    "|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|",
  ];
  for (const r of [...rows].sort((a, b) => a.id - b.id)) {
    const b = budgets.find((x) => x.name === r.name);
    lines.push(
      "| " + [r.id, r.name, r.ring, r.frames, fmt(r.wire), b ? fmt(b.ceilingWire) : "-", fmt(r.decoded), b ? fmt(b.ceilingDecoded) : "-",
        r.decoded > 0 ? (r.wire / r.decoded).toFixed(3) : "-", b ? b.floorRatio : "-", fmt(r.projectedZstd),
        r.integrity.ok ? "ok" : "FAILED: " + (r.integrity.why ?? "")].join(" | ") + " |",
    );
  }
  return lines.join("\n");
}

/** Wire bytes per scenario between two reports (before and after a change). */
export function compareReports(base: ReportRow[], head: ReportRow[]): string {
  const lines = ["| # | scenario | wire before | wire after | change |", "|---:|---|---:|---:|---:|"];
  for (const h of [...head].sort((a, b) => a.id - b.id)) {
    const b = base.find((x) => x.name === h.name);
    const change = b === undefined || b.wire === 0 ? "new" : (((h.wire - b.wire) / b.wire) * 100).toFixed(1) + "%";
    lines.push("| " + [h.id, h.name, b ? fmt(b.wire) : "-", fmt(h.wire), change].join(" | ") + " |");
  }
  return lines.join("\n");
}

