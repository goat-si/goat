// The local servers of a project, read from this machine's host while a screen shows them. The host sends no changes, so the list
// is read again: as often as the host itself looks at its servers, only while the window is visible, and after every action.
import { useSyncExternalStore } from "react";
import type { ProjectServer, ProjectServersReply } from "@goat2/contracts-rs";
import { commandValueAnswer, mergeProjectServerLog, isActiveProjectServer, withProjectServers, type ValueAnswer } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { useHostStatusFlag } from "../host/hostStatusFlag.ts";
import type { CommandResult } from "../host/wire.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";

export type ProjectServersClient = Pick<HostClient,
  "projectServers" | "watchHostStatus" | "listProjectServers" | "readProjectServerLogs" | "projectServerAction" | "setProjectServerKeepRunning" | "stopAllProjectServers">;

export interface ProjectServersView {
  /** null before the first answer. */
  readonly servers: ReadonlyArray<ProjectServer> | null;
  /** Why the last read failed. The servers are then those of the read before it. */
  readonly error: string | null;
}

export const LIST_POLL_MS = 10_000;
export const LOG_POLL_MS = 2_000;
/** The hash that leads to the servers on the project page. */
export const PROJECT_SERVERS_ANCHOR = "project-servers";
const UNREAD: ProjectServersView = { servers: null, error: null };

interface Feed {
  view: ProjectServersView;
  /** Counts the answers of actions. A list that was asked for before the last one is out of date. */
  changes: number;
  reading: Promise<void> | null;
  stop: (() => void) | null;
  readonly listeners: Set<() => void>;
}
const feeds = new WeakMap<object, Map<string, Feed>>();

function feedOf(client: object, projectId: string): Feed {
  const byProject = feeds.get(client) ?? new Map<string, Feed>();
  feeds.set(client, byProject);
  const feed = byProject.get(projectId) ?? { view: UNREAD, changes: 0, reading: null, stop: null, listeners: new Set() };
  byProject.set(projectId, feed);
  return feed;
}

function show(feed: Feed, view: ProjectServersView): void {
  feed.view = view;
  for (const listener of [...feed.listeners]) listener();
}

async function ask(send: () => Promise<CommandResult>): Promise<ValueAnswer<ProjectServersReply>> {
  try {
    return commandValueAnswer<ProjectServersReply>(await send(), "projectServers", "The host did not take this.");
  } catch (error) {
    return { ok: false, message: error instanceof Error ? error.message : String(error), retryable: true };
  }
}

async function readList(client: ProjectServersClient, projectId: string, feed: Feed): Promise<void> {
  for (;;) {
    const asked = feed.changes;
    const answer = await ask(() => client.listProjectServers(projectId));
    if (asked !== feed.changes) continue;
    show(feed, answer.ok ? { servers: answer.value.servers, error: null } : { ...feed.view, error: answer.message });
    return;
  }
}

export function refreshProjectServers(client: ProjectServersClient, projectId: string): Promise<void> {
  const feed = feedOf(client, projectId);
  feed.reading ??= readList(client, projectId, feed).finally(() => { feed.reading = null; });
  return feed.reading;
}

export function watchProjectServers(client: ProjectServersClient, projectId: string, listener: () => void): () => void {
  const feed = feedOf(client, projectId);
  feed.listeners.add(listener);
  if (!feed.stop) {
    const read = () => void refreshProjectServers(client, projectId);
    feed.stop = visibleInterval(read, LIST_POLL_MS);
    read();
  }
  return () => {
    feed.listeners.delete(listener);
    if (feed.listeners.size > 0) return;
    feed.stop?.();
    feed.stop = null;
  };
}

export const readProjectServers = (client: object, projectId: string): ProjectServersView => feedOf(client, projectId).view;

/** Runs one command and shows its answer. After a failure the list is read again: some of it may have happened. null: done. */
export async function changeProjectServers(client: ProjectServersClient, projectId: string, send: () => Promise<CommandResult>, removed?: string): Promise<ValueAnswer<ProjectServersReply>> {
  const feed = feedOf(client, projectId);
  const answer = await ask(send);
  feed.changes += 1;
  if (answer.ok) show(feed, { servers: withProjectServers(feed.view.servers ?? [], answer.value.servers).filter((server) => server.serverId !== removed), error: null });
  else void refreshProjectServers(client, projectId);
  return answer;
}

export const useProjectServersFlag = (client: Partial<ProjectServersClient> | null | undefined): boolean =>
  useHostStatusFlag(client, (host) => host.projectServers?.()) === true;

/** client null: this host has none. */
export function useProjectServers(client: ProjectServersClient | null, projectId: string): ProjectServersView {
  return useSyncExternalStore(
    (listener) => (client ? watchProjectServers(client, projectId, listener) : () => {}),
    () => (client ? readProjectServers(client, projectId) : UNREAD),
    () => UNREAD,
  );
}

export interface ProjectServerLogView { readonly text: string; readonly loaded: boolean; readonly error: string | null }

/** The output of one server while it is watched. The host counts a read as use, so nothing is read otherwise. */
export function createProjectServerLog(client: ProjectServersClient, projectId: string, serverId: string) {
  let view: ProjectServerLogView = { text: "", loaded: false, error: null };
  let reading: Promise<void> | null = null;
  let wasActive = true;
  const listeners = new Set<() => void>();
  const read = async () => {
    const answer = await ask(() => client.readProjectServerLogs(serverId));
    if (answer.ok) wasActive = answer.value.servers.some(isActiveProjectServer);
    const next = answer.ok
      ? { text: mergeProjectServerLog(view.text, answer.value.logs ?? ""), loaded: true, error: null }
      : { ...view, error: answer.message };
    if (next.text === view.text && next.loaded === view.loaded && next.error === view.error) return;
    view = next;
    for (const listener of [...listeners]) listener();
  };
  const refresh = (): Promise<void> => (reading ??= read().finally(() => { reading = null; }));
  /** An ended server writes nothing more until it is started again. */
  const tick = () => {
    const known = readProjectServers(client, projectId).servers?.find((server) => server.serverId === serverId);
    if (wasActive || (known && isActiveProjectServer(known))) void refresh();
  };
  let stop: (() => void) | null = null;
  return {
    read: () => view,
    refresh,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      if (!stop) {
        stop = visibleInterval(tick, LOG_POLL_MS);
        void refresh();
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        stop?.();
        stop = null;
      };
    },
  };
}
