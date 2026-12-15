import type { MemoryFileEntry } from "../../host/memory";
import { webT } from "../../i18n/index.ts";
import { formatRelativeMemoryTime } from "./memoryViewModel";

const opaque = /project_[0-9a-f]{32}|[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}/i;
const readable = (value?: string | null) => (value && !opaque.test(value) ? value.trim() : "");

export function projectTree(files: readonly MemoryFileEntry[]) {
  const families = new Map<string, MemoryFileEntry[]>();
  const loose: MemoryFileEntry[] = [];
  for (const file of files) {
    const match = /^projects\/([^/]+?)(?:\.md|\/.+\.md)$/.exec(file.path);
    const key = match?.[1];
    if (!key) {
      loose.push(file);
      continue;
    }
    const family = families.get(key) ?? [];
    family.push(file);
    families.set(key, family);
  }
  const projects: { prefix: string; name: string; members: MemoryFileEntry[] }[] = [];
  for (const [key, members] of families) {
    const main = members.find((file) => file.path === `projects/${key}.md`);
    if (main && members.length === 1) {
      loose.push(main);
      continue;
    }
    const name =
      members.find((file) => file !== main && readable(file.subtitle))?.subtitle?.trim() ||
      readable(main?.subtitle) ||
      readable(main?.title) ||
      readable(key).replace(/[-_]/g, " ") ||
      webT("settings.memory.tree.project", { number: projects.length + 1 });
    members.sort((a, b) =>
      a === main ? -1 : b === main ? 1 : a.path.localeCompare(b.path, undefined, { numeric: true }),
    );
    projects.push({ prefix: `projects/${key}/`, name, members });
  }
  return { projects, loose };
}

export function projectRow(file: MemoryFileEntry, nowIso?: string) {
  const match = /^projects\/([^/]+)\/(.+)\.md$/.exec(file.path);
  if (!match && !(file.path.startsWith("projects/") && opaque.test(file.path))) return null;
  const slug = match?.[2] ?? "";
  const part = /^part-(\d+)$/.exec(slug)?.[1];
  const section = part
    ? webT("settings.memory.tree.part", { number: part })
    : slug === "history"
      ? webT("settings.memory.tab.history")
      : readable(slug).replace(/[-_/]/g, " ") || webT("settings.memory.tab.overview");
  const title = readable(file.title);
  const summary = readable(file.summary);
  const generated =
    /^(?:.* · )?Part \d+$/i.test(title) ||
    title === `${file.subtitle} (part ${part})` ||
    (slug === "history" && /^(?:.* · )?History$/i.test(title));
  const primary =
    title && title !== slug && !generated
      ? title
      : (part && !summary.startsWith("Continued from:") && summary) || section;
  const time = formatRelativeMemoryTime(file.updatedAt, nowIso ? Date.parse(nowIso) : undefined);
  return { primary, secondary: primary === section ? time : `${section} · ${time}`, titled: true };
}
