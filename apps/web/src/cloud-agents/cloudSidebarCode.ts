// The sidebar's code for cloud sessions is a chunk of its own, loaded once host_status says that this host has a cloud provider that works.
// Until then there is no cloud row, so whoever has a row also has its code.
import { useState, useSyncExternalStore } from "react";
import { cardProjectLabel, type ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { cloudRefOfRow } from "../ui-state/rowPlace.ts";
import { useCloudAgentsFlag } from "./cloudAgentsFlag.ts";
import type { CloudMarksByKey } from "./cloudMarks.ts";
import type { CloudSessionRow } from "./cloudSessions.ts";

type CloudCode = typeof import("./sidebarCloud.ts");
let code: CloudCode | null = null;
let loading: Promise<CloudCode> | null = null;

/** The chunk once it is here. */
export const cloudCode = (): CloudCode | null => code;

function load(): Promise<CloudCode> {
  loading ??= import("./sidebarCloud.ts").then((loaded) => (code = loaded), (error: unknown) => { loading = null; throw error; });
  return loading;
}

const NO_ROWS: ReadonlyArray<CloudSessionRow> = [];
const NO_MARKS: CloudMarksByKey = {};

/** Keeps the sessions fresh while the list is up. A load that failed is tried again when the list comes back. */
function follow(client: HostClient, listener: () => void): () => void {
  let stops: ReadonlyArray<() => void> | null = [];
  void load().then((loaded) => {
    if (stops === null) return;
    stops = [loaded.subscribeCloudSessions(client, listener), loaded.subscribeCloudMarks(listener)];
    listener();
  }, () => {});
  return () => { for (const stop of stops ?? []) stop(); stops = null; };
}

export function useCloudRows(client: HostClient): { readonly rows: ReadonlyArray<CloudSessionRow>; readonly marks: CloudMarksByKey } {
  const on = useCloudAgentsFlag(client);
  const [followed] = useState(() => (listener: () => void) => follow(client, listener));
  const [idle] = useState(() => () => () => {});
  const subscribe = on ? followed : idle;
  const rows = useSyncExternalStore(subscribe, () => (on && code ? code.readCloudSessions(client) : NO_ROWS), () => NO_ROWS);
  const marks = useSyncExternalStore(subscribe, () => (on && code ? code.readCloudMarks() : NO_MARKS), () => NO_MARKS);
  return { rows, marks };
}

/** createCloudCards for one mounted list. */
export function createCloudPlacer(): ReturnType<CloudCode["createCloudCards"]> {
  let place: ReturnType<CloudCode["createCloudCards"]> | null = null;
  return (cards, rows, marks, text, searching) => {
    place ??= code?.createCloudCards() ?? null;
    return place ? place(cards, rows, marks, text, searching) : cards;
  };
}

/** A session's second line: its repository, and that it runs in the cloud. Some providers' icons do not show it. */
export const cloudRowOrigin = (card: Goat2SidebarCard): { readonly projectDisplayName?: string } =>
  cloudRefOfRow(card.id) ? { projectDisplayName: [cardProjectLabel(card), code?.cloudWord()].filter(Boolean).join(" · ") } : {};

const NO_TEXT = { untitled: (provider: string) => provider };
export const cloudCardText = () => code?.cardText ?? NO_TEXT;

const placeForPalette = createCloudPlacer();
/** The threads and cloud sessions that the command palette finds. */
export const withCloudCards = (client: HostClient, cards: Readonly<Record<string, ThreadCard>>): Readonly<Record<string, ThreadCard>> =>
  code ? placeForPalette(cards, code.readCloudSessions(client), code.readCloudMarks(), code.cardText) : cards;
