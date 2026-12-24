// Synthetic workspaces for the composer autocomplete benchmark (scripts/composer-autocomplete-bench.mjs) and its
// regression tests: the same seed always gives the same threads, files, skills and commands.
import type { GlobalSkillEntry, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { ServerProviderSlashCommand } from "@goat2/contracts";
import type { ComposerSkillEntry, SkillSourceKind } from "../composer/composerCatalogTypes.ts";
import type { WorkspacePathEntry } from "../composer/composerPathSearchPort.ts";

/** Every date in a corpus is counted back from here, so a run does not depend on the clock. */
export const CORPUS_NOW = Date.parse("2026-12-24T00:00:00.000Z");

const VERBS = ["Fix", "Review", "Investigate", "Ship", "Refactor", "Audit", "Measure", "Port", "Plan", "Debug"];
const SUBJECTS = [
  "composer autocomplete lag", "sidebar thread list", "VisualStudioCode theme import", "release notes for Nightly",
  "mesh reconnect", "WebSocket backpressure", "terminal scrollback", "Android IME composition", "billing webhook retries",
  "memory search ranking", "입력창 자동완성 지연", "스레드 목록 정렬", "한글 조합 입력", "원격 기기 연결", "메모 검색 품질",
];
const AREAS = ["in apps/web", "on macOS", "for remote threads", "after #7258", "with 2,500 threads", "in goat2-host", "(round 2)", "배포 전 확인"];
const PROJECTS = ["goat", "goat-site", "pen", "bekko", "ademark", "lidge-infra", "mobile-ios", "문서"];

function random(seed: number): () => number {
  let state = seed;
  return () => {
    state = (state * 1664525 + 1013904223) % 4294967296;
    return state / 4294967296;
  };
}

/** `count` open user threads: a third on this machine, the rest spread over seven others. */
export function corpusCards(count: number): Record<string, ThreadCard> {
  const next = random(7);
  const pick = <T>(values: ReadonlyArray<T>): T => values[Math.floor(next() * values.length)] as T;
  const cards: Record<string, ThreadCard> = {};
  for (let i = 0; i < count; i += 1) {
    const id = `thr_${Math.floor(next() * 0xffffffff).toString(16).padStart(8, "0")}${i.toString(16).padStart(8, "0")}`;
    const machine = Math.floor(next() * 11);
    const node = machine < 7 ? `node-${machine}` : null;
    const project = pick(PROJECTS);
    const root = `/home/dev/${project}`;
    const card = {
      id,
      kind: "user",
      title: `${pick(VERBS)} ${pick(SUBJECTS)} ${pick(AREAS)} ${i}`,
      updatedAt: new Date(CORPUS_NOW - i * 240_000).toISOString(),
      projectId: `project-${project}`,
      cardSeq: i + 1,
      engine: { cwd: root },
      workspace: { mode: "local", root },
      ...(node ? { machine: { nodeId: node, name: `build-${machine}` } } : {}),
    } as unknown as ThreadCard;
    cards[node ? `${node}:${id}` : id] = card;
  }
  return cards;
}

const SKILL_SOURCES: ReadonlyArray<SkillSourceKind> = ["workspace", "goat", "codex", "claude", "agents", "antigravity"];
const SKILL_NOUNS = ["review", "release", "browser", "design", "search", "deploy", "notes", "sheets", "triage", "profile"];

export function corpusSkills(count: number): ReadonlyArray<ComposerSkillEntry> {
  const next = random(11);
  return Array.from({ length: count }, (_, i): ComposerSkillEntry => {
    const source = SKILL_SOURCES[i % SKILL_SOURCES.length] as SkillSourceKind;
    const noun = SKILL_NOUNS[Math.floor(next() * SKILL_NOUNS.length)] as string;
    const name = `${noun}-${SKILL_NOUNS[i % SKILL_NOUNS.length]}-${i}`;
    return {
      name,
      displayName: i % 4 === 0 ? `${noun[0]?.toUpperCase()}${noun.slice(1)} 도우미 ${i}` : name,
      description: `Use when the task needs ${noun} work in a repository: reads the project rules, runs the focused checks, records exact commands and results, and reports what was not run. Triggers on "${noun}", "${name}" and follow-up requests about the same change.`,
      source,
      path: `/home/dev/.${source}/skills/${name}/SKILL.md`,
      contentHash: `hash-${i}`,
    };
  });
}

export function corpusGlobalSkills(skills: ReadonlyArray<ComposerSkillEntry>): ReadonlyArray<GlobalSkillEntry> {
  return skills.map((skill) => ({
    name: skill.name,
    displayName: skill.displayName,
    description: skill.description,
    path: skill.path,
    scope: "personal",
    enabled: true,
    source: skill.source === "builtIn" ? "builtin" : skill.source,
  }) as unknown as GlobalSkillEntry);
}

export function corpusCommands(count: number): ReadonlyArray<ServerProviderSlashCommand> {
  return Array.from({ length: count }, (_, i) => ({
    name: `${SKILL_NOUNS[i % SKILL_NOUNS.length]}-command-${i}`,
    description: `Runs the ${SKILL_NOUNS[(i * 3) % SKILL_NOUNS.length]} command on the current change and prints a summary`,
  }) as ServerProviderSlashCommand);
}

export function corpusPaths(count: number): ReadonlyArray<WorkspacePathEntry> {
  return Array.from({ length: count }, (_, i) => ({
    path: `apps/web/src/${SKILL_NOUNS[i % SKILL_NOUNS.length]}/composerFeature${i}.tsx`,
    kind: i % 9 === 0 ? "directory" : "file",
  }));
}

export function corpusProviders(): ReadonlyArray<ServerProviderEntry> {
  return ["codex", "claudeAgent", "antigravity"].map((driver) => ({
    instanceId: driver,
    driver,
    displayName: driver,
    enabled: true,
    probe: {
      status: "ready",
      models: Array.from({ length: 12 }, (_, i) => ({
        slug: `${driver}-model-${i}`, name: `${driver} Model ${i}`, isCustom: false, isLegacy: false, capabilities: null,
      })),
    },
  })) as unknown as ReadonlyArray<ServerProviderEntry>;
}
