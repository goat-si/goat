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
  type EnvironmentId,
  type ProjectId,
  type SuperRoomChange,
  type SuperRoomView,
} from "@goat/contracts";
import { Link } from "@tanstack/react-router";
import { useGT } from "gt-react";
import { useEffect, useRef, useState } from "react";
import { connectionAtomRuntime } from "../../connection/runtime";
import { randomUUID } from "../../lib/utils";
import { useStableCallback } from "../../hooks/useStableCallback";
import { useAtomCommand } from "../../state/use-atom-command";
import { buildThreadRouteParams } from "../../threadRoutes";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
  DialogTrigger,
} from "../ui/dialog";
import { Textarea } from "../ui/textarea";
import { RoomSetup } from "./RoomSetup";

const readRoom = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Read Super room",
  tag: WS_METHODS.superRoomRead,
});
const changeRoom = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Change Super room",
  tag: WS_METHODS.superRoomChange,
});
type Target = { environmentId: EnvironmentId; projectId: ProjectId };

function RoomPanel({ environmentId, projectId, close }: Target & { close: () => void }) {
  const gt = useGT();
  const read = useAtomCommand(readRoom, { reportFailure: false });
  const change = useAtomCommand(changeRoom, { reportFailure: false });
  const canWrite = useAtomValue(changeRoom.permissionAtom(environmentId));
  const [data, setData] = useState<SuperRoomView | null | undefined>(undefined);
  const [error, setError] = useState("");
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
      return;
    }
    setError(String(squashAtomCommandFailure(result)));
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
    setError("");
    try {
      const result = await change({ environmentId, input: { projectId, change: c } });
      if (result._tag !== "Success") {
        setError(String(squashAtomCommandFailure(result)));
        return false;
      }
      await refresh(before);
      return true;
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  const disabled = !canWrite || busy;
  const targets = roomMentions(text, data?.members.map((m) => m.handle) ?? []);
  const status = {
    queued: gt("Queued"),
    running: gt("Running"),
    failed: gt("Failed"),
    done: gt("Delivered"),
    stopped: gt("Stopped"),
    limited: gt("Handoff limit reached"),
  };
  return (
    <DialogPanel>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      {data === undefined && !error && <p role="status">{gt("Loading…")}</p>}
      {data === null && <RoomSetup {...{ environmentId, projectId, disabled, submit }} />}
      {data && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            {data.members.map((m) => (
              <span key={m.handle} className="text-xs text-muted-foreground">
                @{m.handle} · {m.modelSelection.instanceId} / {m.modelSelection.model}
              </span>
            ))}
          </div>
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
          <ol className="space-y-3" aria-label={gt("Room messages")}>
            {data.messages.map((m) => (
              <li key={m.seq} className="rounded-lg border px-3 py-2">
                <strong className="text-sm">{m.author ? "@" + m.author : gt("You")}</strong>
                <p className="whitespace-pre-wrap break-words text-sm">{m.text}</p>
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
                          @{d.handle} · {status[d.state]}{" "}
                          {d.tokens !== null && gt("{count} tokens", { count: d.tokens })}
                        </span>
                        {d.detail && <span>{d.detail}</span>}
                        {member && ["running", "done", "failed"].includes(d.state) && (
                          <Link
                            to="/$environmentId/$threadId"
                            params={buildThreadRouteParams(
                              scopeThreadRef(environmentId, member.threadId),
                            )}
                            onClick={close}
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
                              disabled || text.length + d.handle.length + 2 > ROOM_MESSAGE_LIMIT
                            }
                            onClick={() => {
                              setPages([]);
                              setText((current) =>
                                roomMentions(current, [d.handle]).length
                                  ? current
                                  : "@" + d.handle + " " + current,
                              );
                              request.current = null;
                            }}
                          >
                            {gt("Mention @{handle}", { handle: d.handle })}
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
              </li>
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
                if (!text.trim() || disabled || !data.enabled) return;
                if (
                  await submit({
                    kind: "post",
                    requestId: (request.current ??= randomUUID()),
                    text: text.trim(),
                  })
                ) {
                  setText("");
                  request.current = null;
                }
              }}
            >
              <Textarea
                aria-label={gt("Room message")}
                placeholder={gt("Post an update or @mention a member")}
                maxLength={ROOM_MESSAGE_LIMIT}
                value={text}
                disabled={disabled || !data.enabled}
                onChange={(e) => {
                  setText(e.target.value);
                  request.current = null;
                }}
              />
              <div className="flex items-center justify-between gap-3 text-xs text-muted-foreground">
                <span>
                  {targets.length
                    ? gt("Will wake {members}", { members: targets.map((h) => "@" + h).join(", ") })
                    : gt("No members will be woken")}
                </span>
                <Button
                  type="submit"
                  size="sm"
                  disabled={disabled || !data.enabled || !text.trim()}
                >
                  {gt("Post")}
                </Button>
              </div>
            </form>
          )}
        </>
      )}
    </DialogPanel>
  );
}
export function ProjectSuperRoom({ environmentId, projectId, title }: Target & { title: string }) {
  const gt = useGT();
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger render={<Button size="sm" variant="outline" />}>
        {gt("Super room")}
      </DialogTrigger>
      <DialogPopup className="w-full sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>
            {gt("Super room")} · {title}
          </DialogTitle>
        </DialogHeader>
        {open && (
          <RoomPanel
            key={environmentId + ":" + projectId}
            environmentId={environmentId}
            projectId={projectId}
            close={() => setOpen(false)}
          />
        )}
      </DialogPopup>
    </Dialog>
  );
}
