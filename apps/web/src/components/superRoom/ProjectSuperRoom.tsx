import * as Schema from "effect/Schema";
import { useLocalStorage } from "../../hooks/useLocalStorage";
import { RoomCreationSettings, RoomMemberModels } from "./RoomMemberModels";
import { readRoom } from "./roomCommands";
import type { ModelSelection, RoomProvider } from "@goat/contracts";
import { roomErrorText } from "./roomText";
import {
  createEnvironmentRpcCommand,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import { WS_METHODS } from "@goat/contracts";
import { connectionAtomRuntime } from "../../connection/runtime";
import { useAtomCommand } from "../../state/use-atom-command";
import { randomUUID } from "../../lib/utils";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ProjectId } from "@goat/contracts";
import { useNavigate } from "@tanstack/react-router";
import { useGT } from "gt-react";
import { lazy, Suspense, useRef, useState } from "react";
import { serverEnvironment } from "../../state/server";

const RoomPanel = lazy(() => import("./RoomPanel"));
type Target = { environmentId: EnvironmentId; projectId: ProjectId; roomId?: string | undefined };

export function RoomContent({ environmentId, projectId, roomId }: Target) {
  const gt = useGT();
  const supported = useAtomValue(serverEnvironment.configValueAtom(environmentId), (config) =>
    config
      ? config.environment.capabilities.superRoom === true &&
        config.environment.capabilities.superRoomDirectory === true
      : null,
  );
  const loading = (
    <p role="status" className="p-4">
      {gt("Loading…")}
    </p>
  );
  if (supported === null) return loading;
  if (!supported)
    return (
      <p role="status" className="p-4">
        {gt("Update this environment’s GOAT server to use Super room.")}
      </p>
    );
  return (
    <Suspense fallback={loading}>
      <RoomPanel
        key={environmentId + ":" + projectId + ":" + roomId}
        roomId={roomId}
        environmentId={environmentId}
        projectId={projectId}
      />
    </Suspense>
  );
}

const savedSettingsSchema = Schema.NullOr(RoomCreationSettings);

const create = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Create Super room",
  tag: WS_METHODS.superRoomChange,
});

export function ProjectSuperRoom({ environmentId, projectId }: Target) {
  const gt = useGT();
  const navigate = useNavigate();
  const [previous, saveSettings] = useLocalStorage(
    "goat.superRoom.lastCreation." + environmentId,
    null,
    savedSettingsSchema,
  );
  const change = useAtomCommand(create, { reportFailure: false });
  const supported = useAtomValue(
    serverEnvironment.configValueAtom(environmentId),
    (config) => config?.environment.capabilities.superRoomSessions === true,
  );
  const allowed = useAtomValue(create.permissionAtom(environmentId));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef<string | null>(null);
  const lock = useRef(false);
  const [providers, setProviders] = useState<readonly RoomProvider[] | null>(null);
  const read = useAtomCommand(readRoom, { reportFailure: false });
  const supportsModels = useAtomValue(
    serverEnvironment.configValueAtom(environmentId),
    (c) => c?.environment.capabilities.superRoomMemberModels === true,
  );
  async function openSetup() {
    if (lock.current) return;
    if (!supportsModels) {
      setError(gt("Update this environment’s GOAT server to use Super room."));
      return;
    }
    lock.current = true;
    setBusy(true);
    setError("");
    try {
      const roomId = pending.current ?? randomUUID();
      pending.current = roomId;
      const result = await read({ environmentId, input: { projectId, roomId } });
      if (result._tag === "Success") setProviders(result.value.providers);
      else setError(String(squashAtomCommandFailure(result)));
    } catch (cause) {
      setError(String(cause));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  async function createRoom(selections: ModelSelection[], settings: RoomCreationSettings) {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setError("");
    const roomId = pending.current ?? randomUUID();
    pending.current = roomId;
    try {
      const result = await change({
        environmentId,
        input: { projectId, roomId, change: { kind: "create", selections } },
      });
      if (result._tag === "Success") {
        saveSettings(settings);
        await navigate({
          to: "/super-room/$roomEnvironmentId/$projectId",
          params: { roomEnvironmentId: environmentId, projectId },
          search: { roomId },
        });
        setProviders(null);
        pending.current = null;
      } else {
        setError(String(squashAtomCommandFailure(result)));
      }
    } catch (cause) {
      setError(String(cause));
    }
    lock.current = false;
    setBusy(false);
  }
  if (!supported || !allowed) return null;
  return (
    <>
      {gt(". Or ")}
      <button
        type="button"
        className="pointer-events-auto cursor-pointer rounded-sm text-inherit underline decoration-muted-foreground/50 underline-offset-2 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
        disabled={busy}
        aria-busy={busy}
        onClick={() => void openSetup()}
      >
        {gt("New group chat")}
      </button>
      {providers && (
        <RoomMemberModels
          providers={providers}
          previous={previous}
          creating
          busy={busy}
          error={roomErrorText(gt, error)}
          onConfirm={createRoom}
          onClose={() => {
            setProviders(null);
            setError("");
            pending.current = null;
          }}
        />
      )}
      {!providers && error && (
        <p role="alert" className="w-full break-words text-center text-xs text-destructive">
          {roomErrorText(gt, error)}
        </p>
      )}
    </>
  );
}
