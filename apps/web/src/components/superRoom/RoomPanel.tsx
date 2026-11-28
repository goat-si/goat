import { useAtomValue } from "@effect/atom-react";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import {
  createEnvironmentRpcCommand,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import {
  ROOM_MESSAGE_LIMIT,
  WS_METHODS,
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
import { useEffect, useRef, useState } from "react";
import { connectionAtomRuntime } from "../../connection/runtime";
import { randomUUID } from "../../lib/utils";
import { useStableCallback } from "../../hooks/useStableCallback";
import { useAtomCommand } from "../../state/use-atom-command";
import { buildThreadRouteParams } from "../../threadRoutes";
import { Button } from "../ui/button";
import { useClientSettings } from "../../hooks/useSettings";
import {
  brandProviderInstanceEntries,
  deriveProviderInstanceEntries,
} from "../../providerInstances";
import { serverEnvironment } from "../../state/server";
import { RoomMessageRow } from "./RoomMessageRow";
import { RoomProviderInput } from "./RoomProviderInput";
import { roomAddresses } from "./roomAddresses";

const readRoom = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Read Super room",
  tag: WS_METHODS.superRoomRead,
});
const changeRoom = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Change Super room",
  tag: WS_METHODS.superRoomChange,
});
type Target = { environmentId: EnvironmentId; projectId: ProjectId };

export default function RoomPanel({ environmentId, projectId }: Target) {
  const gt = useGT();
  const locale = useLocale();
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const clock = new Intl.DateTimeFormat(locale, {
    dateStyle: "short",
    timeStyle: "medium",
    ...(timestampFormat === "locale" ? {} : { hour12: timestampFormat === "12-hour" }),
  });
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
  const [text, setText] = useState("");
  const request = useRef<string | null>(null);
  const [pages, setPages] = useState<number[]>([]);
  const before = pages.at(-1);
  const generation = useRef(0);
  const refresh = useStableCallback(async (page: number | undefined) => {
    const id = ++generation.current;
    const result = await read({
      environmentId,
      input: { projectId, ...(page === undefined ? {} : { before: page }) },
    });
    if (id !== generation.current) return;
    if (result._tag === "Success") {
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
      const result = await change({ environmentId, input: { projectId, change: c } });
      if (result._tag === "Success") {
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
  const handles = data?.providers.map((p) => p.handle) ?? [];
  const addresses = roomAddresses(data?.providers ?? [], data?.members);
  const encoded = addresses.encode(text.trim());
  const targets = roomMentions(encoded, handles);
  const unknown = roomMentionTokens(encoded).find((token) => !resolveRoomMention(token, handles));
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
          <div className="flex flex-wrap items-center justify-between gap-2">
            <label className="flex items-center gap-2 text-sm">
              {gt("Automatic handoffs per message")}
              <select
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
          </div>
          <ol
            className="flex-1 min-h-0 overflow-y-auto space-y-4 py-3"
            aria-label={gt("Room messages")}
          >
            {data.messages.map((m) => (
              <RoomMessageRow
                key={m.seq}
                message={m}
                name={m.author ? addresses.name(m.author) : gt("You")}
                provider={m.author ? iconsByHandle.get(m.author) : undefined}
                clock={clock}
              >
                <p className="whitespace-pre-wrap break-words text-sm">
                  {addresses.format(m.text)}
                </p>
                {data.deliveries
                  .filter((d) => d.seq === m.seq)
                  .map((d) => {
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
                              text.length + addresses.name(d.handle).length + 2 > ROOM_MESSAGE_LIMIT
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
              </RoomMessageRow>
            ))}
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
              className="space-y-2"
              onSubmit={async (e) => {
                e.preventDefault();
                if (
                  !encoded ||
                  encoded.length > ROOM_MESSAGE_LIMIT ||
                  unknown ||
                  disabled ||
                  !data.enabled
                )
                  return;
                const requestId = request.current ?? randomUUID();
                request.current = requestId;
                if (
                  await submit({
                    kind: "post",
                    requestId,
                    text: encoded,
                  })
                ) {
                  setText("");
                  request.current = null;
                }
              }}
            >
              <RoomProviderInput
                value={text}
                disabled={disabled || !data.enabled}
                providers={data.providers}
                address={addresses.name}
                onChange={(value) => {
                  setText(value);
                  request.current = null;
                }}
              />
              <div className="flex items-center justify-between gap-3 text-xs text-muted-foreground">
                <span>
                  {unknown
                    ? gt("Unknown provider @{handle}", { handle: unknown })
                    : targets.length
                      ? gt("Will wake {members}", {
                          members: targets.map((h) => "@" + addresses.name(h)).join(", "),
                        })
                      : gt("No members will be woken")}
                </span>
                <Button
                  type="submit"
                  size="sm"
                  disabled={
                    disabled ||
                    !data.enabled ||
                    !encoded ||
                    encoded.length > ROOM_MESSAGE_LIMIT ||
                    Boolean(unknown)
                  }
                >
                  {gt("Post")}
                </Button>
              </div>
            </form>
          )}
        </>
      )}
    </section>
  );
}
