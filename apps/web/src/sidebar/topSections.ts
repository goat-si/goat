import { useSyncExternalStore } from "react";
import { newId } from "@goat2/client";
import { useOptionalHostClient, useOptionalHostSelector } from "../host/HostProvider.tsx";
import { cardsSettled } from "../host/store.ts";
import { setTopSectionJoin } from "./newThreadSection.ts";

// Device-local shortcuts. Members use HostClient thread keys, including the machine for remote cards.
export interface TopSection {
  readonly id: string;
  readonly title: string;
  readonly collapsed: boolean;
  readonly members: readonly string[];
  /** Lists every thread past the Threads per section limit (#7555). Never saved; folding the section ends it. */
  readonly showAll: boolean;
}
export interface TopSections {
  readonly sections: readonly TopSection[];
  readonly hideInProjects: boolean;
  /** One-line rows: the project line moves into the row's hover tooltip (#6109). Stored only when on. */
  readonly compact: boolean;
}
const storageKey = "goat2:sidebar:top-sections:v1";
const empty: TopSections = { sections: [], hideInProjects: false, compact: false };
const nonempty = (value: unknown): value is string => typeof value === "string" && !!value.trim();

function decode(raw: string | null): TopSections {
  if (!raw) return empty;
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed?.sections)) return empty;
    const ids = new Set<string>();
    const seen = new Set<string>();
    const sections: TopSection[] = [];
    for (const section of parsed.sections) {
      if (!nonempty(section?.id) || ids.has(section.id) || !nonempty(section.title) || !Array.isArray(section.members)) continue;
      ids.add(section.id);
      const members: string[] = [];
      for (const member of section.members) {
        if (!nonempty(member) || seen.has(member)) continue;
        seen.add(member);
        members.push(member);
      }
      const collapsed = section.collapsed === true;
      const showAll = !collapsed && current.sections.some(item => item.id === section.id && item.showAll);
      sections.push({ id: section.id, title: section.title, collapsed, members, showAll });
    }
    return { sections, hideInProjects: parsed.hideInProjects === true, compact: parsed.compact === true };
  } catch {
    return empty;
  }
}

const listeners = new Set<() => void>();
let current = empty;
let lastRaw: string | null = null;
export function readTopSections(): TopSections {
  try {
    const raw = globalThis.localStorage.getItem(storageKey);
    if (lastRaw !== raw) {
      current = decode(raw);
      lastRaw = raw;
    }
  } catch {
    // Storage may be disabled. Keep this window's in-memory snapshot.
  }
  return current;
}

function notify() {
  for (const listener of listeners) listener();
}
function onStorage(event: StorageEvent) {
  if (event.key === storageKey || event.key === null) notify();
}
export function subscribeTopSections(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1) window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(listener);
    if (!listeners.size) window.removeEventListener("storage", onStorage);
  };
}

type Action =
  | { type: "create"; title: string; member?: string | undefined }
  | { type: "rename"; id: string; title: string }
  | { type: "move"; id: string; delta: -1 | 1 }
  | { type: "collapse" | "delete" | "showAll"; id: string }
  | { type: "collapseAll"; collapsed: boolean }
  | { type: "add" | "remove"; id: string; member: string }
  | { type: "visibility" | "compact" };

export function changeTopSections(action: Action) {
  const state = readTopSections();
  const sections = [...state.sections];
  const at = "id" in action ? sections.findIndex(s => s.id === action.id) : -1;
  const section = sections[at];
  if ("id" in action && !section) return;
  if ("title" in action && !action.title.trim()) return;
  if (action.type === "visibility") {
    current = { ...state, hideInProjects: !state.hideInProjects };
  } else if (action.type === "compact") {
    current = { ...state, compact: !state.compact };
  } else if (action.type === "collapseAll") {
    const { collapsed } = action;
    if (sections.every(item => item.collapsed === collapsed)) return;
    current = { ...state, sections: sections.map(item => ({ ...item, collapsed, showAll: !collapsed && item.showAll })) };
  } else {
    if (action.type === "create") {
      sections.push({ id: newId(), title: action.title.trim(), collapsed: false, members: [], showAll: false });
    } else if (section) {
      switch (action.type) {
        case "rename": sections[at] = { ...section, title: action.title.trim() }; break;
        case "collapse": sections[at] = { ...section, collapsed: !section.collapsed, showAll: false }; break;
        case "showAll": sections[at] = { ...section, showAll: !section.showAll }; break;
        case "delete": sections.splice(at, 1); break;
        case "move": {
          if (!sections[at + action.delta]) return;
          sections.splice(at, 1);
          sections.splice(at + action.delta, 0, section);
          break;
        }
        case "remove": sections[at] = { ...section, members: section.members.filter(key => key !== action.member) }; break;
      }
    }
    if ((action.type === "create" || action.type === "add") && action.member) {
      const target = action.type === "create" ? sections.length - 1 : at;
      for (const [index, item] of sections.entries()) {
        const members = item.members.filter(key => key !== action.member);
        if (index === target) members.push(action.member);
        sections[index] = { ...item, members };
      }
    }
    current = { ...state, sections };
  }
  try {
    const { compact, ...stored } = current;
    const raw = JSON.stringify(compact ? current : stored, (name, value) => name === "showAll" ? undefined : value);
    globalThis.localStorage.setItem(storageKey, raw);
    lastRaw = raw;
  } catch {
    // A full storage area still allows changes for this session.
  }
  notify();
}

// #6109: a thread started from a section's + joins that section.
setTopSectionJoin((id, member) => changeTopSections({ type: "add", id, member }));

// A new synchronized subscription (including reconnect) restores shortcuts beyond the first
// project page. HostClient skips loaded cards and groups the rest by owning machine.
export function useTopSections() {
  const client = useOptionalHostClient();
  const subscription = useOptionalHostSelector(client, s =>
    s.connection === "open" && cardsSettled(s.state) ? s.state.cardsSubId : null, null);
  const partial = client?.projectPages?.partial;
  const subscribe = (changed: () => void) => {
    const restore = () => {
      if (!client || !subscription || !partial) return;
      const keys = readTopSections().sections.flatMap(section => section.members);
      if (keys.length) void client.lookupProjectCards(keys);
    };
    restore();
    return subscribeTopSections(() => { restore(); changed(); });
  };
  return useSyncExternalStore(subscribe, readTopSections, readTopSections);
}
