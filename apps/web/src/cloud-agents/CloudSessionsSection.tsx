// The thread sidebar's Cloud section, after the thread shelves: what needs a person, what works, then the rest. It shows only while
// there are sessions. A click reads what this machine knows and wakes nothing.
import { useState, useSyncExternalStore } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import { CollapsibleSectionHeader } from "../components/ui/collapsible-section-header.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { CloudStateMark } from "./CloudStateMark.tsx";
import { openCloudDialog, useCloudDialog } from "./cloudDialogs.ts";
import { cloudGroup, cloudState, type CloudGroup } from "./cloudLifecycle.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { readCloudSessions, subscribeCloudSessions, type CloudSessionRow } from "./cloudSessions.ts";
import "../i18n/groups/cloudAgents.ts";

const OPEN_KEY = "goat2:sidebar:cloud-open";
const PAGE = 5;
const ORDER: ReadonlyArray<CloudGroup> = ["needs", "working", "rest"];

const readOpen = () => { try { return window.localStorage.getItem(OPEN_KEY) !== "0"; } catch { return true; } };
const writeOpen = (open: boolean) => { try { window.localStorage.setItem(OPEN_KEY, open ? "1" : "0"); } catch { /* Storage can be unavailable. The choice holds until a reload. */ } };

/** Needs a person first, then what works, then the rest. The newest first in each. */
export function groupedSessions(rows: ReadonlyArray<CloudSessionRow>, provider: string | null): CloudSessionRow[] {
  const shown = provider === null ? rows : rows.filter((row) => row.session.providerId === provider);
  return ORDER.flatMap((group) => shown.filter((row) => cloudGroup(row.session.lifecycle) === group));
}

const nameOf = (repository: string | undefined) => repository?.split("/").at(-1) ?? null;

function SessionRow({ row, active, onOpen }: { readonly row: CloudSessionRow; readonly active: boolean; readonly onOpen: () => void }) {
  const t = useWebT();
  const { session, machine } = row;
  const { label, driver } = cloudProviderMeta(session.providerId);
  // As a thread row: a working session steps back in weight and ink (DESIGN.md §8.1).
  const working = cloudState(session.lifecycle).tone === "working";
  return (
    <li className="list-none">
      <button type="button" data-cloud-session={session.id} data-lifecycle={session.lifecycle} aria-current={active ? "true" : undefined} onClick={onOpen}
        className={"flex w-full min-w-0 cursor-pointer items-start gap-2 rounded-(--radius-row) px-2 py-1.5 text-left text-sidebar-foreground outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring" + (active ? " bg-sidebar-row-selected" : " hover:bg-sidebar-row-hover")}>
        <span className="mt-0.5 inline-flex size-3.5 shrink-0 items-center justify-center"><ProviderGlyph driver={driver} size={14} /></span>
        <span className="flex min-w-0 flex-1 flex-col">
          <span dir="auto" className={"truncate text-[13px] leading-[18px] " + (working ? "text-(--fg-muted)" : "font-semibold")}>{session.title || t("cloudAgents.session.untitled", { provider: label })}</span>
          <span className="flex min-w-0 items-center gap-1.5 text-sidebar-muted-foreground text-xs leading-4">
            <CloudStateMark lifecycle={session.lifecycle} />
            <span className="min-w-0 truncate">{[t(cloudState(session.lifecycle).label), nameOf(session.repository), machine?.name].filter(Boolean).join(" · ")}</span>
          </span>
        </span>
      </button>
    </li>
  );
}

export function CloudSessionsSection({ client }: { readonly client: HostClient }) {
  const t = useWebT();
  const [subscribe] = useState(() => (listener: () => void) => subscribeCloudSessions(client, listener));
  const rows = useSyncExternalStore(subscribe, () => readCloudSessions(client));
  const dialog = useCloudDialog();
  const [open, setOpen] = useState(readOpen);
  const [provider, setProvider] = useState<string | null>(null);
  const [count, setCount] = useState(PAGE);
  if (rows.length === 0) return null;
  const providers = [...new Set(rows.map((row) => row.session.providerId))];
  const filter = provider !== null && providers.includes(provider) ? provider : null;
  const shown = groupedSessions(rows, filter);
  const toggle = () => { setOpen(!open); writeOpen(!open); };
  return (
    <section aria-label={t("cloudAgents.sidebar.title")} data-cloud-sessions="" className="mx-0.5 flex min-h-0 shrink-0 flex-col px-1">
      <CollapsibleSectionHeader expanded={open} onClick={toggle} data-cloud-sessions-toggle="" accessory={<span className="font-normal tabular-nums">{rows.length}</span>}>
        {t("cloudAgents.sidebar.title")}
      </CollapsibleSectionHeader>
      {open ? (
        <div className="flex min-h-0 flex-col">
          {providers.length > 1 ? (
            <div role="group" aria-label={t("cloudAgents.sidebar.filter")} className="goat2-segmented mb-1 flex-wrap self-start">
              {[null, ...providers].map((id) => (
                <button key={id ?? "all"} type="button" aria-pressed={filter === id} data-cloud-filter={id ?? "all"} onClick={() => { setProvider(id); setCount(PAGE); }}
                  className="goat2-segment">
                  {id === null ? t("cloudAgents.sidebar.all") : cloudProviderMeta(id).label}
                </button>
              ))}
            </div>
          ) : null}
          <ul className="flex max-h-64 min-h-0 flex-col gap-px overflow-y-auto">
            {shown.slice(0, count).map((row) => (
              <SessionRow key={(row.machine?.nodeId ?? "") + row.session.id} row={row} active={dialog?.kind === "session" && dialog.id === row.session.id}
                onOpen={() => openCloudDialog({ kind: "session", client, id: row.session.id, machine: row.machine })} />
            ))}
            {shown.length > count ? (
              <li className="list-none">
                <button type="button" onClick={() => setCount(count + PAGE)} className="flex h-7 w-full cursor-pointer items-center rounded-lg px-2 text-left text-sidebar-muted-foreground text-xs outline-none hover:bg-sidebar-row-hover focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring">
                  {t("cloudAgents.sidebar.more", { count: Math.min(PAGE, shown.length - count) })}
                </button>
              </li>
            ) : null}
          </ul>
        </div>
      ) : null}
    </section>
  );
}
