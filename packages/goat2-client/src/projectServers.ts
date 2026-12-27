// The local servers of projects as a screen keeps them: the list after an answer, and output longer than one read of it.
import type { ProjectServer } from "@goat2/contracts-rs";

/** It runs, or is about to. */
export const isActiveProjectServer = (server: ProjectServer): boolean => server.status === "starting" || server.status === "running";

/** The list with the servers of an answer in it. Their places stay. */
export function withProjectServers(known: ReadonlyArray<ProjectServer>, answered: ReadonlyArray<ProjectServer>): ReadonlyArray<ProjectServer> {
  const newer = new Map(answered.map((server) => [server.serverId, server]));
  const kept = known.map((server) => newer.get(server.serverId) ?? server);
  return [...kept, ...answered.filter((server) => !known.some((old) => old.serverId === server.serverId))];
}

/** The most output a screen keeps of one server. The host sends the last 64 KiB. */
export const PROJECT_SERVER_LOG_CHARS = 256 * 1024;
/** Fewer equal characters than this may be chance. */
const SURE_OVERLAP_CHARS = 256;

/** How many characters at the end of text are also the start of next (the prefix function of Knuth, Morris and Pratt). */
function overlapLength(text: string, next: string): number {
  const borders = new Int32Array(next.length);
  const extend = (matched: number, char: number): number => {
    let length = matched;
    while (length > 0 && next.charCodeAt(length) !== char) length = borders[length - 1] ?? 0;
    return next.charCodeAt(length) === char ? length + 1 : length;
  };
  for (let at = 1; at < next.length; at += 1) borders[at] = extend(borders[at - 1] ?? 0, next.charCodeAt(at));
  let matched = 0;
  for (let at = Math.max(0, text.length - next.length); at < text.length; at += 1) matched = extend(matched, text.charCodeAt(at));
  return matched;
}

/** null: the two do not connect. */
function continued(shown: string, tail: string): string | null {
  const overlap = overlapLength(shown, tail);
  const isSure = overlap > 0 && overlap >= Math.min(SURE_OVERLAP_CHARS, shown.length / 2, tail.length / 2);
  return isSure ? shown.slice(0, shown.length - overlap) + tail : null;
}

/**
 * The output shown so far, continued by the end of it that the host sent last. What that end no longer holds stays, up to
 * PROJECT_SERVER_LOG_CHARS. The last line may have grown or changed since then. An end that does not connect replaces everything:
 * the server started again, or wrote more than one read holds.
 */
export function mergeProjectServerLog(shown: string, tail: string): string {
  const text = continued(shown, tail) ?? continued(shown.slice(0, shown.lastIndexOf("\n") + 1), tail) ?? tail;
  if (text.length <= PROJECT_SERVER_LOG_CHARS) return text;
  const cut = text.length - PROJECT_SERVER_LOG_CHARS;
  return text.slice(text.indexOf("\n", cut - 1) + 1 || cut);
}
