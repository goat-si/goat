import { RoomOutbox } from "./RoomOutbox";
import { RoomMemberModels } from "./RoomMemberModels";
import type { RoomProvider } from "@goat/contracts";
import { roomErrorText } from "./roomText";
import { createPortal } from "react-dom";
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
  type RoomReference,
  type RoomMessage,
  type SuperRoomChange,
  type SuperRoomView,
} from "@goat/contracts";
import { useGT, useLocale } from "gt-react";
import { lazy, Suspense, Fragment, useEffect, useLayoutEffect, useRef, useState } from "react";
import { readRoom, changeRoom } from "./roomCommands";
import { randomUUID } from "../../lib/utils";
import { useStableCallback } from "../../hooks/useStableCallback";
import { useAtomCommand } from "../../state/use-atom-command";
import { ArrowUpIcon, LoaderCircleIcon, PencilIcon, SquareIcon } from "../solar";
import { Popover, PopoverTrigger, PopoverPopup } from "../ui/popover";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";
import { providerInstanceInitials } from "@goat/client-runtime/state/provider-instance-display";
import { Button, InlineButton } from "../ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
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
import { RoomAnswerComparison } from "./RoomAnswerComparison";
import { RoomExecutionLayout, useExecutionPanel } from "./RoomExecutionLayout";
import { PendingApprovalNotice, RoomHandoffTrail } from "./RoomHandoffTrail";
import { RoomReplyActions } from "./RoomReplyActions";
import { RoomMessageRow } from "./RoomMessageRow";
import { RoomProviderInput } from "./RoomProviderInput";
import { roomAddresses } from "./roomAddresses";

const RoomFilePreview = lazy(() => import("./RoomFilePreview"));

const MAX_HEADER_AVATARS = 5;

type Target = { environmentId: EnvironmentId; projectId: ProjectId; roomId?: string | undefined };

function locate(list: HTMLOListElement | null, seq: number) {
  if (!list) return false;
  const row = list.querySelector<HTMLElement>(`[data-room-seq="${seq}"]`);
  if (!row) return false;
  row.focus({ preventScroll: true });
  const bounds = row.getBoundingClientRect();
  const listTop = list.getBoundingClientRect().top + list.clientTop;
  const inset = Math.max(0, (list.clientHeight - bounds.height) / 2);
  list.scrollTop += bounds.top - listTop - inset;
  return true;
}

export default function RoomPanel(props: Target) {
  return (
    <RoomExecutionLayout key={JSON.stringify([props.environmentId, props.projectId, props.roomId])}>
      <RoomConversation {...props} />
    </RoomExecutionLayout>
  );
}

function RoomConversation({ environmentId, projectId, roomId }: Target) {
  const panel = useExecutionPanel();
  const [file, setFile] = useState<{
    cwd: string;
    path: string;
    line?: number | undefined;
    revision: number;
  }>();
  function previewFile(cwd: string, path: string, line: number | undefined) {
    setFile((previous) => ({ cwd, path, line, revision: (previous?.revision ?? 0) + 1 }));
    panel.select("file");
  }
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
  const [operation, setOperation] = useState<SuperRoomChange["kind"] | null>(null);
  const busy = operation !== null;
  const lock = useRef(false);
  const [queuedMode, setQueuedMode] = useState<"note" | "auto" | "all" | undefined>(undefined);
  const [editing, setEditing] = useState<{
    requestId: string;
    text: string;
    revision?: number;
  } | null>(null);
  const [text, setText] = useState("");
  const [reference, setReference] = useState<RoomReference | null>(null);
  const [hasNewReplies, setHasNewReplies] = useState(false);
  const pendingJump = useRef<number | null>(null);
  const newestSeq = useRef(0);
  const composer = useRef<HTMLFormElement>(null);
  const request = useRef<string | null>(null);
  const [pages, setPages] = useState<number[]>([]);
  const before = pages.at(-1);
  const messageList = useRef<HTMLOListElement>(null);
  const followLatest = useRef(true);
  const loadedPage = useRef<number | undefined>(undefined);
  function startReview(seqs: number[], handle: string, instruction: string) {
    setEditing(null);
    setQueuedMode(undefined);
    setReference({ seqs, handle });
    if (instruction) setText((draft) => (draft ? draft + "\n" + instruction : instruction));
    request.current = null;
    setPages([]);
    requestAnimationFrame(() => composer.current?.querySelector("textarea")?.focus());
  }
  function jumpTo(seq: number) {
    followLatest.current = false;
    if (locate(messageList.current, seq)) return;
    pendingJump.current = seq;
    setPages((previous) => [...previous, seq + 1]);
  }
  // oxlint-disable-next-line goat/react-effect-budget -- align the viewport after the refreshed messages and delivery rows have been laid out.
  useLayoutEffect(() => {
    if (!data) return;
    const list = messageList.current;
    if (pendingJump.current !== null && locate(list, pendingJump.current)) {
      pendingJump.current = null;
      return;
    }
    if (list && loadedPage.current === undefined && followLatest.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [data, messageList, pendingJump]);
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
      if (page === undefined) {
        const lastSeq = result.value.messages.at(-1)?.seq ?? 0;
        if (followLatest.current) setHasNewReplies(false);
        else if (result.value.messages.some((m) => m.author && m.seq > newestSeq.current))
          setHasNewReplies(true);
        newestSeq.current = lastSeq;
      }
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
    setOperation(c.kind);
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
    setOperation(null);
    return sent;
  }
  const disabled = !canWrite || busy;
  const memberTrigger = useRef<HTMLButtonElement>(null);
  const [membersOpen, setMembersOpen] = useState(false);
  const [editingProvider, setEditingProvider] = useState<RoomProvider | null>(null);
  const editedMember = data?.members.find((m) => m.handle === editingProvider?.handle);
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
  const editingNote = queuedMode === "note" && !reference;
  const encoded = editingNote || reference ? text.trim() : addresses.encode(text.trim());
  const mentions = editingNote || reference ? [] : roomMentionTokens(encoded);
  const mode = reference || mentions.length ? "auto" : (queuedMode ?? "all");
  const audience = reference
    ? [reference.handle]
    : roomAudienceTokens(mentions, routing ? mode : undefined, members, data?.defaultHandle);
  const unknown = audience.find((token) => !resolveRoomMention(token, rosterHandles));
  const targets = [
    ...new Set(audience.flatMap((token) => resolveRoomMention(token, rosterHandles) ?? [])),
  ];
  const active = (data?.deliveries ?? []).filter(
    (d) => d.state === "running" || d.state === "queued",
  );
  const onlyActive = active.length === 1 ? active[0] : undefined;
  const outbox = data?.outbox ?? [];
  const turnActive = data?.turnActive ?? active.length > 0;
  const willQueue = turnActive || outbox.length > 0;
  const queueUnavailable = willQueue && data?.outbox === undefined;
  const sendLabel = busy
    ? gt("Loading…")
    : editing
      ? gt("Save changes")
      : willQueue
        ? gt("Queue")
        : gt("Post");
  const stopping = operation === "stopHandoff" || operation === "cancelHandoff";
  function stopDelivery(d: SuperRoomView["deliveries"][number]) {
    if ((d.state === "running" || d.state === "queued") && d.runningAttempt != null)
      return submit({
        kind: "stopHandoff",
        seq: d.seq,
        handle: d.handle,
        attempt: d.runningAttempt,
      });
    if (d.state === "queued" && d.cancellableAttempt != null)
      return submit({
        kind: "cancelHandoff",
        seq: d.seq,
        handle: d.handle,
        attempt: d.cancellableAttempt,
      });
  }
  const offline = targets.filter((handle) => !handles.includes(handle));
  const unavailable = routing && !editingNote && (offline.length > 0 || !audience.length);
  const directedLabel = gt("Will wake {members}", {
    members: targets.map((h) => "@" + addresses.name(h)).join(", "),
  });
  const answersByQuestion = new Map<number, RoomMessage[]>();
  const seenAnswerSeqs = new Set<number>();
  for (const answer of [...(data?.messages ?? []), ...(data?.answers ?? [])]) {
    if (!answer.author || answer.parentSeq === undefined || seenAnswerSeqs.has(answer.seq))
      continue;
    seenAnswerSeqs.add(answer.seq);
    const replies = answersByQuestion.get(answer.parentSeq);
    if (replies) replies.push(answer);
    else answersByQuestion.set(answer.parentSeq, [answer]);
  }
  const status = {
    queued: gt("Queued"),
    running: gt("Running"),
    failed: gt("Failed"),
    done: gt("Delivered"),
    stopped: gt("Stopped"),
    limited: gt("Handoff limit reached"),
  };
  return (
    <section className="mx-auto flex min-h-0 min-w-0 w-full max-w-4xl flex-1 flex-col gap-3 px-4 py-3 sm:px-6">
      {editingProvider && (
        <RoomMemberModels
          providers={[editingProvider]}
          finalFocus={memberTrigger}
          initial={editedMember?.modelSelection}
          busy={busy}
          error={roomErrorText(gt, changeError)}
          onClose={() => setEditingProvider(null)}
          onConfirm={async ([selection]) => {
            if (!selection) return;
            if (
              await submit(
                editedMember
                  ? { kind: "memberModel", selection }
                  : { kind: "membership", handle: editingProvider.handle, active: true, selection },
              )
            )
              setEditingProvider(null);
          }}
        />
      )}
      {panel.selected === "file" &&
        file &&
        panel.host &&
        createPortal(
          <Suspense fallback={<p role="status">{gt("Loading…")}</p>}>
            <RoomFilePreview
              environmentId={environmentId}
              {...file}
              onClose={() => panel.select(null)}
            />
          </Suspense>,
          panel.host,
        )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {roomErrorText(gt, error)}
        </p>
      )}
      {data === undefined && !error && <p role="status">{gt("Loading…")}</p>}
      {data && (
        <>
          <header className="flex shrink-0 items-center justify-between gap-2 border-b border-border/60 pb-2">
            {canManageMembers && (
              <Popover open={membersOpen} onOpenChange={setMembersOpen}>
                <PopoverTrigger
                  ref={memberTrigger}
                  render={<Button variant="ghost-muted" size="compact" />}
                >
                  <span aria-hidden="true" className="flex -space-x-1.5">
                    {data.members.slice(0, MAX_HEADER_AVATARS).map(({ handle }) => {
                      const entry = iconsByHandle.get(handle);
                      const name = addresses.name(handle);
                      return (
                        <Tooltip key={handle}>
                          <TooltipTrigger
                            render={
                              <span
                                role="img"
                                aria-label={name}
                                className="grid size-6 shrink-0 place-items-center rounded-full border border-background bg-muted text-3xs font-semibold text-foreground"
                              />
                            }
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
                          </TooltipTrigger>
                          <TooltipPopup>{name}</TooltipPopup>
                        </Tooltip>
                      );
                    })}
                  </span>
                  {data.members.length > MAX_HEADER_AVATARS && (
                    <span aria-hidden="true" className="text-muted-foreground">
                      ...
                    </span>
                  )}
                  <span>{gt("Group members ({count})", { count: data.members.length })}</span>
                </PopoverTrigger>
                <PopoverPopup
                  width="lg"
                  align="start"
                  padding="none"
                  finalFocus={editingProvider ? false : undefined}
                >
                  <ul className="divide-y divide-border/55 px-3">
                    {Array.from(
                      new Set([
                        ...data.members.map((m) => m.handle),
                        ...data.providers.map((p) => p.handle),
                      ]),
                    ).map((handle) => {
                      const member = data.members.find((m) => m.handle === handle);
                      const joined = !!member;
                      const provider = data.providers.find(
                        (p) => p.handle === handle && p.models?.length,
                      );
                      const edit = () => {
                        if (provider) {
                          setChangeError("");
                          setMembersOpen(false);
                          setEditingProvider(provider);
                        }
                      };
                      const name = addresses.name(handle);
                      const icon = iconsByHandle.get(handle);
                      const model = member?.modelSelection?.model;
                      const modelLabel =
                        provider?.models?.find((m) => m.slug === model)?.name ?? model;
                      return (
                        <li
                          key={handle}
                          className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-3 py-2.5"
                        >
                          <span
                            aria-hidden="true"
                            className="grid size-8 place-items-center rounded-lg bg-muted text-xs font-semibold text-foreground ring-1 ring-inset ring-border/60"
                          >
                            {icon ? (
                              <ProviderInstanceIcon
                                {...icon}
                                displayName={name}
                                iconClassName="size-4"
                              />
                            ) : (
                              providerInstanceInitials(name)
                            )}
                          </span>
                          <div className="min-w-0">
                            <span className="block text-sm font-medium leading-5 [overflow-wrap:anywhere]">
                              {name}
                            </span>
                            {model && (
                              <div className="flex min-w-0 text-xs leading-5">
                                <Tooltip>
                                  <TooltipTrigger
                                    render={
                                      provider && !disabled ? (
                                        <InlineButton
                                          tone="muted"
                                          className="max-w-full"
                                          onClick={edit}
                                        />
                                      ) : (
                                        <span className="flex max-w-full text-muted-foreground" />
                                      )
                                    }
                                  >
                                    <span className="truncate">{modelLabel}</span>
                                    {provider && !disabled && (
                                      <PencilIcon
                                        className="ms-1 size-3 shrink-0 opacity-60"
                                        aria-hidden="true"
                                      />
                                    )}
                                  </TooltipTrigger>
                                  <TooltipPopup>
                                    <span className="[overflow-wrap:anywhere]">{model}</span>
                                  </TooltipPopup>
                                </Tooltip>
                              </div>
                            )}
                          </div>
                          <Button
                            size="xs"
                            variant={joined ? "ghost-destructive" : "secondary"}
                            disabled={disabled}
                            onClick={() =>
                              !joined && provider
                                ? edit()
                                : void submit({ kind: "membership", handle, active: !joined })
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
            {!data.enabled && (
              <Button
                className="ms-auto"
                size="xs"
                variant="outline"
                disabled={disabled}
                onClick={() => void submit({ kind: "settings", enabled: true, limit: data.limit })}
              >
                {gt("Resume Super mode")}
              </Button>
            )}
          </header>
          <ol
            ref={messageList}
            onScroll={(event) => {
              const list = event.currentTarget;
              followLatest.current = list.scrollHeight - list.clientHeight - list.scrollTop <= 24;
              if (followLatest.current) setHasNewReplies(false);
            }}
            className="flex-1 min-h-0 overflow-y-auto space-y-5 px-1 py-3"
            aria-label={gt("Room messages")}
          >
            {data.messages.map((m, index) => {
              const deliveries = data.deliveries.filter((d) => d.seq === m.seq);
              const parentSeq = m.parentSeq;
              const answers = answersByQuestion.get(m.seq) ?? [];
              const counts = new Map<keyof typeof status, number>();
              for (const d of deliveries) counts.set(d.state, (counts.get(d.state) ?? 0) + 1);
              const dayLabel = (value: string | null | undefined) =>
                value && Number.isFinite(Date.parse(value))
                  ? calendar.format(Date.parse(value))
                  : "";
              const day = dayLabel(m.postedAt ?? m.activityAt);
              const trail = (
                <RoomHandoffTrail
                  {...(m.author ? { sender: addresses.name(m.author) } : {})}
                  deliveries={deliveries}
                  name={addresses.name}
                  status={status}
                  environmentId={environmentId}
                  members={data.members}
                  disabled={disabled}
                  onChange={submit}
                  onJump={jumpTo}
                  onMention={
                    data.enabled
                      ? (handle) => {
                          if (data.answers) {
                            startReview([m.seq], handle, "");
                            return;
                          }
                          const mention = "@" + addresses.name(handle) + " ";
                          if (mention.length + text.length > ROOM_MESSAGE_LIMIT) return;
                          setPages([]);

                          setText((current) =>
                            roomMentions(addresses.encode(current), [handle]).length
                              ? current
                              : mention + current,
                          );
                          request.current = null;
                        }
                      : undefined
                  }
                />
              );

              const prev = data.messages[index - 1];
              const cwd = m.worktreePath ?? project?.workspaceRoot;
              return (
                <Fragment key={m.seq}>
                  {day && day !== dayLabel(prev?.postedAt ?? prev?.activityAt) && (
                    <li className="flex items-center gap-3 text-2xs text-muted-foreground before:h-px before:flex-1 before:bg-border/50 after:h-px after:flex-1 after:bg-border/50">
                      {day}
                    </li>
                  )}
                  <RoomMessageRow
                    message={m}
                    name={m.author ? addresses.name(m.author) : gt("You")}
                    provider={m.author ? iconsByHandle.get(m.author) : undefined}
                    clock={clock}
                  >
                    {parentSeq !== undefined && (
                      <button
                        type="button"
                        className="mb-1.5 text-xs text-muted-foreground cursor-pointer rounded-sm underline decoration-muted-foreground/60 underline-offset-4 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
                        onClick={() => jumpTo(m.question?.seq ?? parentSeq)}
                      >
                        {m.question
                          ? gt("Reply to #{seq}", { seq: m.question.number })
                          : gt("Open")}
                      </button>
                    )}
                    {m.reference && (
                      <div className="mb-1 flex flex-wrap gap-2 text-xs text-muted-foreground">
                        {m.reference.seqs.map((seq) => (
                          <button
                            key={seq}
                            type="button"
                            className="cursor-pointer rounded-sm underline decoration-muted-foreground/60 underline-offset-4 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
                            onClick={() => jumpTo(seq)}
                          >
                            {gt("Quoted reply #{seq}", { seq })}
                          </button>
                        ))}
                      </div>
                    )}
                    <ChatMarkdown
                      onPreviewFile={cwd ? (path, line) => previewFile(cwd, path, line) : undefined}
                      text={addresses.format(m.text)}
                      cwd={cwd ?? undefined}
                      environmentId={environmentId}
                      lineBreaks={m.author === null || shouldPreserveAssistantLineBreaks(m.text)}
                      parseRawHtml={m.author !== null}
                      headingLevelOffset={MESSAGE_HEADING_LEVEL}
                      className={
                        m.author === null ? "text-message-foreground user-message-markdown" : ""
                      }
                    />
                    {m.author && data.answers && (
                      <RoomReplyActions
                        message={m}
                        members={availableMembers}
                        disabled={disabled || !data.enabled}
                        name={addresses.name}
                        onReview={startReview}
                      />
                    )}
                    {answers.length >= 2 && (
                      <RoomAnswerComparison
                        onPreviewFile={previewFile}
                        answers={answers}
                        members={availableMembers}
                        defaultHandle={data.defaultHandle}
                        environmentId={environmentId}
                        cwd={project?.workspaceRoot ?? undefined}
                        name={addresses.name}
                        format={addresses.format}
                        disabled={disabled || !data.enabled}
                        onReview={startReview}
                      />
                    )}
                    {deliveries.length > 0 &&
                      (m.author ? (
                        trail
                      ) : (
                        <details
                          open={deliveries.some((d) => d.state !== "done")}
                          className="mt-2 text-xs text-muted-foreground"
                        >
                          <summary className="w-fit max-w-full cursor-pointer rounded-sm hover:text-foreground">
                            {[
                              ...(deliveries.length > 1 && data.answers
                                ? [
                                    gt("{done}/{total} replied", {
                                      done: answers.length,
                                      total: deliveries.length,
                                    }),
                                  ]
                                : []),
                              ...Array.from(counts)
                                .filter(
                                  ([state]) =>
                                    state !== "done" || !data.answers || deliveries.length < 2,
                                )
                                .map(([state, count]) => status[state] + " " + count),
                            ].join(" · ")}
                          </summary>
                          {trail}
                        </details>
                      ))}
                  </RoomMessageRow>
                  {deliveries.map(
                    (d) =>
                      d.state === "running" &&
                      d.preview && (
                        <li key={d.handle} className="ms-10 min-w-0">
                          <div className="mb-1 flex items-baseline gap-2">
                            <strong className="text-sm">{addresses.name(d.handle)}</strong>
                            <span className="text-xs text-muted-foreground">{status.running}</span>
                          </div>
                          <div className="whitespace-pre-wrap break-words">
                            {addresses.format(d.preview)}
                          </div>
                        </li>
                      ),
                  )}
                </Fragment>
              );
            })}
          </ol>
          <div className="flex gap-2">
            {before === undefined && hasNewReplies && (
              <Button
                size="xs"
                variant="outline"
                onClick={() => {
                  followLatest.current = true;
                  setHasNewReplies(false);
                  if (messageList.current)
                    messageList.current.scrollTo({ top: messageList.current.scrollHeight });
                }}
              >
                {gt("New replies")}
              </Button>
            )}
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
            <div
              className="relative mx-2 -mb-6 shrink-0 space-y-1 rounded-t-xl border border-border bg-card px-3 pt-2 pb-4 empty:hidden"
              aria-live="polite"
            >
              {active.map((delivery) => {
                if (delivery.state !== "running") return null;
                const thread =
                  delivery.threadId ?? members.find((m) => m.handle === delivery.handle)?.threadId;
                if (!thread) return null;
                const key = JSON.stringify([delivery.seq, delivery.handle]);
                return (
                  <PendingApprovalNotice
                    key={key}
                    thread={scopeThreadRef(environmentId, thread)}
                    action={{
                      member: addresses.name(delivery.handle),
                      open: () => panel.select(key),
                    }}
                  />
                );
              })}
            </div>
          )}
          {before === undefined && outbox.length > 0 && (
            <RoomOutbox
              outbox={outbox}
              disabled={disabled}
              canEdit={(item) =>
                !!data.canEditQueued &&
                !text &&
                !reference &&
                !editing &&
                (data.enabled || item.mode === "note")
              }
              format={addresses.format}
              submit={submit}
              onEdit={(item) => {
                setEditing(item);
                request.current = null;
                setQueuedMode(item.mode);
                setReference(item.reference ?? null);
                setText(addresses.format(item.text));
                requestAnimationFrame(() => composer.current?.querySelector("textarea")?.focus());
              }}
            />
          )}
          {before === undefined && (
            <form
              ref={composer}
              className="relative shrink-0 rounded-2xl border border-border bg-card px-3 pb-2 pt-1 shadow-sm focus-within:border-ring/60"
              onSubmit={async (e) => {
                e.preventDefault();
                if (
                  queueUnavailable ||
                  !encoded ||
                  encoded.length > ROOM_MESSAGE_LIMIT ||
                  unavailable ||
                  unknown ||
                  disabled ||
                  (!data.enabled && !editingNote)
                )
                  return;
                const requestId = request.current ?? randomUUID();
                request.current = requestId;
                if (
                  await submit({
                    ...(editing
                      ? {
                          kind: "editQueued" as const,
                          requestId: editing.requestId,
                          previousText: editing.text,
                          ...(editing.revision !== undefined
                            ? { previousRevision: editing.revision }
                            : {}),
                        }
                      : {
                          kind: "post" as const,
                          requestId,
                          ...(data.outbox ? { ordered: true } : {}),
                        }),
                    text: encoded,
                    ...(routing ? { mode } : {}),
                    ...(reference ? { reference } : {}),
                  })
                ) {
                  setEditing(null);
                  setQueuedMode(undefined);
                  setText("");
                  setReference(null);
                  request.current = null;
                }
              }}
            >
              {reference && (
                <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                  {reference.seqs.map((seq) => (
                    <button
                      type="button"
                      key={seq}
                      className="cursor-pointer rounded-sm underline decoration-muted-foreground/60 underline-offset-4 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
                      onClick={() => jumpTo(seq)}
                    >
                      {gt("Quoted reply #{seq}", { seq })}
                    </button>
                  ))}
                  <Button
                    size="xs"
                    variant="ghost"
                    type="button"
                    onClick={() => {
                      setReference(null);
                      request.current = null;
                    }}
                  >
                    {gt("Clear reference")}
                  </Button>
                </div>
              )}
              <RoomProviderInput
                value={text}
                placeholder={
                  reference
                    ? gt("Reply to {member}", { member: addresses.name(reference.handle) })
                    : routing
                      ? gt("Message everyone, or @mention a member to message them directly.")
                      : undefined
                }
                disabled={disabled || (!data.enabled && !editingNote)}
                providers={availableMembers}
                mentionsEnabled={!editingNote && !reference}
                address={addresses.name}
                onChange={(value) => {
                  setText(value);
                  request.current = null;
                }}
              />
              <div className="flex items-end justify-between gap-2">
                <div className="min-w-0">
                  {editing && (
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => {
                        setEditing(null);
                        setText("");
                        setReference(null);
                        setQueuedMode(undefined);
                        request.current = null;
                      }}
                    >
                      {gt("Cancel")}
                    </Button>
                  )}
                  {encoded && (
                    <p className="text-xs text-muted-foreground" role="status">
                      {editingNote
                        ? gt("Note only")
                        : unknown
                          ? gt("Unknown provider @{handle}", { handle: unknown })
                          : offline.length
                            ? gt("Unavailable: {members}", {
                                members: offline.map(addresses.name).join(", "),
                              })
                            : unavailable
                              ? gt("No providers available")
                              : targets.length
                                ? directedLabel
                                : gt("No members will be woken")}
                    </p>
                  )}
                </div>
                {!encoded && active.length > 1 && operation !== "post" ? (
                  <Popover>
                    <PopoverTrigger
                      aria-label={gt("Stop")}
                      title={gt("Stop")}
                      render={<Button type="button" size="icon" className="size-8" />}
                    >
                      <SquareIcon className="size-3.5 fill-current" aria-hidden="true" />
                    </PopoverTrigger>
                    <PopoverPopup align="end">
                      {active.map((d) => (
                        <Button
                          key={JSON.stringify([d.seq, d.handle])}
                          className="w-full justify-between"
                          size="sm"
                          variant="ghost"
                          disabled={
                            disabled || (d.runningAttempt == null && d.cancellableAttempt == null)
                          }
                          onClick={() => void stopDelivery(d)}
                        >
                          {addresses.name(d.handle)} · {status[d.state]}
                          {stopping ? (
                            <LoaderCircleIcon className="size-3 animate-spin" />
                          ) : (
                            gt("Stop")
                          )}
                        </Button>
                      ))}
                    </PopoverPopup>
                  </Popover>
                ) : !encoded && onlyActive && operation !== "post" ? (
                  <Button
                    type="button"
                    size="icon"
                    className="size-8"
                    aria-label={gt("Stop")}
                    title={gt("Stop")}
                    aria-busy={stopping}
                    disabled={
                      disabled ||
                      (onlyActive.runningAttempt == null && onlyActive.cancellableAttempt == null)
                    }
                    onClick={() => void stopDelivery(onlyActive)}
                  >
                    {stopping ? (
                      <LoaderCircleIcon className="size-3 animate-spin" />
                    ) : (
                      <SquareIcon className="size-3.5 fill-current" aria-hidden="true" />
                    )}
                  </Button>
                ) : (
                  <Button
                    aria-label={sendLabel}
                    title={sendLabel}
                    aria-busy={operation === "post" || operation === "editQueued"}
                    type="submit"
                    className="h-8"
                    size={willQueue || editing ? "sm" : "icon"}
                    disabled={
                      disabled ||
                      (!data.enabled && !editingNote) ||
                      queueUnavailable ||
                      unavailable ||
                      !encoded ||
                      encoded.length > ROOM_MESSAGE_LIMIT ||
                      Boolean(unknown)
                    }
                  >
                    {operation === "post" || operation === "editQueued" ? (
                      <LoaderCircleIcon className="size-4 animate-spin" />
                    ) : editing || willQueue ? (
                      sendLabel
                    ) : (
                      <ArrowUpIcon className="size-4" />
                    )}
                  </Button>
                )}
              </div>
            </form>
          )}
        </>
      )}
    </section>
  );
}
