import { useAtomValue } from "@effect/atom-react";
import { scopeProjectRef, scopeThreadRef } from "@goat/client-runtime/environment";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import {
  ROOM_MESSAGE_LIMIT,
  roomAudienceTokens,
  roomMentions,
  roomMentionTokens,
  resolveRoomMention,
  type EnvironmentId,
  type ProjectId,
  type SuperRoomChange,
  type SuperRoomView,
} from "@goat/contracts";
import { Link } from "@tanstack/react-router";
import { useGT, useLocale } from "gt-react";
import * as Schema from "effect/Schema";
import { useLocalStorage } from "../../hooks/useLocalStorage";
import { Fragment, useEffect, useLayoutEffect, useRef, useState } from "react";
import { readRoom, changeRoom } from "./roomCommands";
import { randomUUID } from "../../lib/utils";
import { useStableCallback } from "../../hooks/useStableCallback";
import { useAtomCommand } from "../../state/use-atom-command";
import { buildThreadRouteParams } from "../../threadRoutes";
import { ArrowUpIcon, Settings2Icon } from "../solar";
import { Popover, PopoverTrigger, PopoverPopup } from "../ui/popover";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";
import { providerInstanceInitials } from "@goat/client-runtime/state/provider-instance-display";
import { Button } from "../ui/button";
import { useClientSettings } from "../../hooks/useSettings";
import {
  brandProviderInstanceEntries,
  deriveProviderInstanceEntries,
} from "../../providerInstances";
import { serverEnvironment } from "../../state/server";
import { shouldPreserveAssistantLineBreaks } from "@goat/shared/markdownPipeline";
import { useProject } from "../../state/entities";
import ChatMarkdown from "../ChatMarkdown";
import { MESSAGE_HEADING_LEVEL } from "../chat/TimelineRowParts";
import { RoomMessageRow } from "./RoomMessageRow";
import { RoomProviderInput } from "./RoomProviderInput";
import { roomAddresses } from "./roomAddresses";

const replyModeSchema = Schema.Literals(["auto", "all", "note"]);

type Target = { environmentId: EnvironmentId; projectId: ProjectId; roomId?: string | undefined };

export default function RoomPanel({ environmentId, projectId, roomId }: Target) {
  const gt = useGT();
  const locale = useLocale();
  const project = useProject(scopeProjectRef(environmentId, projectId));
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const clock = new Intl.DateTimeFormat(locale, {
    timeStyle: "short",
    ...(timestampFormat === "locale" ? {} : { hour12: timestampFormat === "12-hour" }),
  });
  const calendar = new Intl.DateTimeFormat(locale, { dateStyle: "long" });
  const providers = useAtomValue(serverEnvironment.providersValueAtom(environmentId));
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const derived = deriveProviderInstanceEntries(providers ?? []);
  const providerEntries = config ? brandProviderInstanceEntries(derived, config.settings) : derived;
  const iconsByHandle = new Map<string, (typeof providerEntries)[number]>(
    providerEntries.map((p) => [p.instanceId, p]),
  );
  const read = useAtomCommand(readRoom, { reportFailure: false });
  const change = useAtomCommand(changeRoom, { reportFailure: false });
  const canWrite = useAtomValue(changeRoom.permissionAtom(environmentId));
  const [data, setData] = useState<SuperRoomView>();
  const [readError, setReadError] = useState("");
  const [changeError, setChangeError] = useState("");
  const error = changeError || readError;
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const [mode, setMode] = useLocalStorage(
    "goat.superRoom.replyMode." + JSON.stringify([environmentId, projectId, roomId ?? null]),
    "auto",
    replyModeSchema,
  );
  const [text, setText] = useState("");
  const request = useRef<string | null>(null);
  const [pages, setPages] = useState<number[]>([]);
  const before = pages.at(-1);
  const messageList = useRef<HTMLOListElement>(null);
  const followLatest = useRef(true);
  const loadedPage = useRef<number | undefined>(undefined);
  // oxlint-disable-next-line goat/react-effect-budget -- align the viewport after the refreshed messages and delivery rows have been laid out.
  useLayoutEffect(() => {
    if (!data) return;
    const list = messageList.current;
    if (list && loadedPage.current === undefined && followLatest.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [data]);
  const generation = useRef(0);
  const refresh = useStableCallback(async (page: number | undefined) => {
    const id = ++generation.current;
    const result = await read({
      environmentId,
      input: {
        projectId,
        ...(roomId ? { roomId } : {}),
        ...(page === undefined ? {} : { before: page }),
      },
    });
    if (id !== generation.current) return;
    if (result._tag === "Success") {
      if (loadedPage.current !== page) followLatest.current = page === undefined;
      loadedPage.current = page;
      setData(result.value);
      setReadError("");
      return;
    }
    setReadError(String(squashAtomCommandFailure(result)));
  });
  // oxlint-disable-next-line goat/react-effect-budget -- follow the room only while its dialog is mounted.
  useEffect(() => {
    let closed = false;
    let timeout: ReturnType<typeof setTimeout>;
    const poll = async () => {
      await refresh(before);
      if (!closed) timeout = setTimeout(() => void poll(), 3000);
    };
    void poll();
    return () => {
      closed = true;
      clearTimeout(timeout);
      generation.current++;
    };
  }, [before, refresh]);
  async function submit(c: SuperRoomChange) {
    if (lock.current || !canWrite) return false;
    lock.current = true;
    setBusy(true);
    setChangeError("");
    let sent = false;
    try {
      const result = await change({
        environmentId,
        input: { projectId, ...(roomId ? { roomId } : {}), change: c },
      });
      if (result._tag === "Success") {
        if (c.kind === "post") followLatest.current = true;
        await refresh(before);
        sent = true;
      } else {
        setChangeError(String(squashAtomCommandFailure(result)));
      }
    } catch (error) {
      setChangeError(String(error));
    }
    lock.current = false;
    setBusy(false);
    return sent;
  }
  const disabled = !canWrite || busy;
  const canManageMembers = config?.environment.capabilities.superRoomSessions === true;
  const routing = data?.defaultHandle !== undefined;
  const availableMembers =
    routing || canManageMembers
      ? (data?.providers.filter((p) => data.members.some((m) => m.handle === p.handle)) ?? [])
      : (data?.providers ?? []);
  const handles: readonly string[] = availableMembers.map((p) => p.handle);
  const members = data?.members ?? [];
  const rosterHandles = routing ? members.map((member) => member.handle) : handles;
  const addresses = roomAddresses(data?.providers ?? [], members);
  const note = routing && mode === "note";
  const encoded = note ? text.trim() : addresses.encode(text.trim());
  const mentions = note ? [] : roomMentionTokens(encoded);
  const audience = roomAudienceTokens(mentions, routing ? mode : undefined, members, data?.defaultHandle);
  const unknown = audience.find((token) => !resolveRoomMention(token, rosterHandles));
  const targets = [
    ...new Set(audience.flatMap((token) => resolveRoomMention(token, rosterHandles) ?? [])),
  ];
  const offline = targets.filter((handle) => !handles.includes(handle));
  const unavailable = routing && !note && (offline.length > 0 || !audience.length);
  const directedLabel = gt("Will wake {members}", {
    members: targets.map((h) => "@" + addresses.name(h)).join(", "),
  });
  const status = {
    queued: gt("Queued"),
    running: gt("Running"),
    failed: gt("Failed"),
    done: gt("Delivered"),
    stopped: gt("Stopped"),
    limited: gt("Handoff limit reached"),
  };
  return (
    <section className="mx-auto flex min-h-0 w-full max-w-4xl flex-1 flex-col gap-3 px-4 py-3 sm:px-6">
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      {data === undefined && !error && <p role="status">{gt("Loading…")}</p>}
      {data && (
        <>
          <header className="flex shrink-0 items-center justify-between gap-2 border-b border-border/60 pb-2">
            {canManageMembers && (
              <Popover>
                <PopoverTrigger className="inline-flex items-center gap-2 rounded-lg px-2 py-1 text-xs text-muted-foreground hover:bg-muted hover:text-foreground">
                  <span aria-hidden="true" className="flex -space-x-1.5">
                    {data.members.slice(0, 3).map(({ handle }) => {
                      const entry = iconsByHandle.get(handle);
                      const name = addresses.name(handle);
                      return (
                        <span
                          key={handle}
                          className="grid size-6 place-items-center rounded-full border border-background bg-muted text-[10px] font-semibold text-foreground"
                        >
                          {entry ? (
                            <ProviderInstanceIcon
                              {...entry}
                              displayName={name}
                              iconClassName="size-3.5"
                            />
                          ) : (
                            providerInstanceInitials(name)
                          )}
                        </span>
                      );
                    })}
                  </span>
                  <span>
                    {gt("Group members")} ({data.members.length})
                  </span>
                </PopoverTrigger>
                <PopoverPopup width="md" align="start" className="text-sm">
                  {routing && data.members.length > 0 && (
                    <label className="mt-2 flex items-center gap-2">
                      {gt("Default responder")}
                      <select
                        value={data.defaultHandle ?? ""}
                        disabled={disabled}
                        onChange={(e) =>
                          void submit({ kind: "defaultMember", handle: e.target.value })
                        }
                      >
                        {data.members.map((m) => (
                          <option
                            key={m.handle}
                            value={m.handle}
                            disabled={!availableMembers.some((p) => p.handle === m.handle)}
                          >
                            {addresses.name(m.handle)}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                  <ul className="mt-2 space-y-1">
                    {Array.from(
                      new Set([
                        ...data.members.map((m) => m.handle),
                        ...data.providers.map((p) => p.handle),
                      ]),
                    ).map((handle) => {
                      const joined = data.members.some((m) => m.handle === handle);
                      return (
                        <li key={handle} className="flex items-center justify-between">
                          <span>{addresses.name(handle)}</span>
                          <Button
                            size="xs"
                            variant="outline"
                            disabled={disabled}
                            onClick={() =>
                              void submit({ kind: "membership", handle, active: !joined })
                            }
                          >
                            {joined ? gt("Remove") : gt("Add")}
                          </Button>
                        </li>
                      );
                    })}
                  </ul>
                </PopoverPopup>
              </Popover>
            )}
            <div className="ms-auto flex items-center gap-1">
              {!data.enabled && (
                <Button
                  size="xs"
                  variant="outline"
                  disabled={disabled}
                  onClick={() =>
                    void submit({ kind: "settings", enabled: true, limit: data.limit })
                  }
                >
                  {gt("Resume Super mode")}
                </Button>
              )}
              <Popover>
                <PopoverTrigger
                  aria-label={gt("Settings")}
                  title={gt("Settings")}
                  className="grid size-8 place-items-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground"
                >
                  <Settings2Icon className="size-4" />
                </PopoverTrigger>
                <PopoverPopup width="md" align="end" className="space-y-3 text-sm">
                  <label className="flex items-center gap-2 text-sm">
                    {gt("Automatic handoffs per message")}
                    <select
                      className="ms-auto rounded-md border px-2 py-1"
                      disabled={disabled}
                      value={data.limit}
                      onChange={(e) =>
                        void submit({
                          kind: "settings",
                          enabled: data.enabled,
                          limit: Number(e.target.value),
                        })
                      }
                    >
                      {Array.from({ length: 9 }, (_, i) => (
                        <option key={i}>{i}</option>
                      ))}
                    </select>
                  </label>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={disabled}
                    onClick={() =>
                      void submit({ kind: "settings", enabled: !data.enabled, limit: data.limit })
                    }
                  >
                    {data.enabled ? gt("Stop further dispatch") : gt("Resume Super mode")}
                  </Button>
                </PopoverPopup>
              </Popover>
            </div>
          </header>
          <ol
            ref={messageList}
            onScroll={(event) => {
              const list = event.currentTarget;
              followLatest.current = list.scrollHeight - list.clientHeight - list.scrollTop <= 24;
            }}
            className="flex-1 min-h-0 overflow-y-auto space-y-5 px-1 py-3"
            aria-label={gt("Room messages")}
          >
            {data.messages.map((m, index) => {
              const deliveries = data.deliveries.filter((d) => d.seq === m.seq);
              const counts = new Map<keyof typeof status, number>();
              for (const d of deliveries) counts.set(d.state, (counts.get(d.state) ?? 0) + 1);
              const dayLabel = (value: string | null | undefined) =>
                value && Number.isFinite(Date.parse(value))
                  ? calendar.format(Date.parse(value))
                  : "";
              const day = dayLabel(m.postedAt ?? m.activityAt);
              const prev = data.messages[index - 1];
              return (
                <Fragment key={m.seq}>
                  {day && day !== dayLabel(prev?.postedAt ?? prev?.activityAt) && (
                    <li className="flex items-center gap-3 text-[11px] text-muted-foreground before:h-px before:flex-1 before:bg-border/50 after:h-px after:flex-1 after:bg-border/50">
                      {day}
                    </li>
                  )}
                  <RoomMessageRow
                    message={m}
                    name={m.author ? addresses.name(m.author) : gt("You")}
                    provider={m.author ? iconsByHandle.get(m.author) : undefined}
                    clock={clock}
                  >
                    <ChatMarkdown
                      text={addresses.format(m.text)}
                      cwd={project?.workspaceRoot ?? undefined}
                      environmentId={environmentId}
                      lineBreaks={m.author === null || shouldPreserveAssistantLineBreaks(m.text)}
                      parseRawHtml={m.author !== null}
                      headingLevelOffset={MESSAGE_HEADING_LEVEL}
                      className={
                        m.author === null ? "text-message-foreground user-message-markdown" : ""
                      }
                    />
                    {deliveries.length > 0 && (
                      <details className="mt-2 text-xs text-muted-foreground">
                        <summary className="w-fit max-w-full cursor-pointer rounded-sm hover:text-foreground">
                          {m.author && deliveries.length === 1 && (
                            <>
                              {addresses.name(m.author)} → {addresses.name(deliveries[0]!.handle)}{" "}
                              ·{" "}
                            </>
                          )}
                          {Array.from(counts, ([state, count]) => status[state] + " " + count).join(
                            " · ",
                          )}
                        </summary>
                        {deliveries.map((d) => {
                          const member = data.members.find((r) => r.handle === d.handle);
                          return (
                            <div
                              key={d.handle}
                              className="mt-1 flex flex-wrap items-center gap-2 text-xs text-muted-foreground"
                            >
                              <span>
                                {addresses.name(d.handle)} · {status[d.state]}{" "}
                                {d.tokens !== null && gt("{count} tokens", { count: d.tokens })}
                              </span>
                              {d.detail && <span>{d.detail}</span>}
                              {member && ["running", "failed"].includes(d.state) && (
                                <Link
                                  to="/$environmentId/$threadId"
                                  params={buildThreadRouteParams(
                                    scopeThreadRef(environmentId, member.threadId),
                                  )}
                                >
                                  {gt("Open thread")}
                                </Link>
                              )}
                              {d.state === "limited" && data.enabled && (
                                <Button
                                  type="button"
                                  size="xs"
                                  variant="outline"
                                  disabled={
                                    disabled ||
                                    text.length + addresses.name(d.handle).length + 2 >
                                      ROOM_MESSAGE_LIMIT
                                  }
                                  onClick={() => {
                                    setPages([]);
                                    setText((current) =>
                                      roomMentions(addresses.encode(current), [d.handle]).length
                                        ? current
                                        : "@" + addresses.name(d.handle) + " " + current,
                                    );
                                    request.current = null;
                                  }}
                                >
                                  {gt("Mention @{handle}", { handle: addresses.name(d.handle) })}
                                </Button>
                              )}
                              {d.retryable && (
                                <Button
                                  size="xs"
                                  variant="outline"
                                  disabled={disabled}
                                  onClick={() =>
                                    void submit({ kind: "retry", seq: m.seq, handle: d.handle })
                                  }
                                >
                                  {gt("Retry")}
                                </Button>
                              )}
                            </div>
                          );
                        })}
                      </details>
                    )}
                  </RoomMessageRow>
                </Fragment>
              );
            })}
          </ol>
          <div className="flex gap-2">
            {data.messages.length === 50 && (
              <Button
                size="xs"
                variant="ghost"
                onClick={() => setPages([...pages, data.messages[0]?.seq ?? 0])}
              >
                {gt("Older messages")}
              </Button>
            )}
            {before !== undefined && (
              <Button size="xs" variant="ghost" onClick={() => setPages(pages.slice(0, -1))}>
                {gt("Newer messages")}
              </Button>
            )}
          </div>
          {before === undefined && (
            <form
              className="relative shrink-0 rounded-2xl border border-border bg-muted/40 px-3 pb-2 pt-1 shadow-sm focus-within:border-ring/60"
              onSubmit={async (e) => {
                e.preventDefault();
                if (
                  !encoded ||
                  encoded.length > ROOM_MESSAGE_LIMIT ||
                  unavailable ||
                  unknown ||
                  disabled ||
                  (!data.enabled && !note)
                )
                  return;
                const requestId = request.current ?? randomUUID();
                request.current = requestId;
                if (
                  await submit({
                    kind: "post",
                    requestId,
                    text: encoded,
                    ...(routing ? { mode: !note && mentions.length ? "auto" : mode } : {}),
                  })
                ) {
                  setText("");
                  request.current = null;
                }
              }}
            >
              <RoomProviderInput
                value={text}
                placeholder={routing ? gt("Room message") : undefined}
                disabled={disabled || (!data.enabled && !note)}
                mentionsEnabled={!note}
                providers={availableMembers}
                address={addresses.name}
                onChange={(value) => {
                  setText(value);
                  request.current = null;
                }}
              />
              <div className="flex items-end justify-between gap-2">
                <div className="min-w-0">
                  {routing && (
                    <select
                      className="max-w-full truncate rounded-md bg-transparent px-1 py-1 text-xs text-muted-foreground hover:bg-muted hover:text-foreground"
                      aria-label={gt("Reply mode")}
                      value={mode}
                      disabled={disabled}
                      onChange={(e) => {
                        setMode(e.target.value as typeof mode);
                        request.current = null;
                      }}
                    >
                      <option value="auto">
                        {mentions.length && mode === "auto" && !unknown
                          ? directedLabel
                          : data.defaultHandle
                            ? gt("Direct messages are answered by {member}", {
                                member: addresses.name(data.defaultHandle),
                              })
                            : gt("Direct message to group")}
                      </option>
                      <option value="all">
                        {mentions.length && mode === "all" && !unknown
                          ? directedLabel
                          : gt("@All members") + " (" + data.members.length + ")"}
                      </option>
                      <option value="note">{gt("Note only")}</option>
                    </select>
                  )}
                  {(unknown || (!note && unavailable) || !routing) && (
                    <p className="text-xs text-muted-foreground" role="status">
                      {unknown
                        ? gt("Unknown provider @{handle}", { handle: unknown })
                        : offline.length
                          ? gt("Unavailable: {members}", {
                              members: offline.map(addresses.name).join(", "),
                            })
                          : unavailable
                            ? gt("Choose available members or save as a note")
                            : targets.length
                              ? gt("Will wake {members}", {
                                  members: targets.map((h) => "@" + addresses.name(h)).join(", "),
                                })
                              : gt("No members will be woken")}
                    </p>
                  )}
                </div>
                <Button
                  aria-label={gt("Post")}
                  title={gt("Post")}
                  className="size-8 shrink-0 rounded-full p-0"
                  type="submit"
                  size="sm"
                  disabled={
                    disabled ||
                    (!data.enabled && !note) ||
                    unavailable ||
                    !encoded ||
                    encoded.length > ROOM_MESSAGE_LIMIT ||
                    Boolean(unknown)
                  }
                >
                  <ArrowUpIcon className="size-4" />
                </Button>
              </div>
            </form>
          )}
        </>
      )}
    </section>
  );
}
