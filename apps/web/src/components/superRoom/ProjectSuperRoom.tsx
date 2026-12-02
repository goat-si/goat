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
import { Button } from "../ui/button";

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

const create = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Create Super room",
  tag: WS_METHODS.superRoomChange,
});

export function ProjectSuperRoom({ environmentId, projectId }: Target) {
  const gt = useGT();
  const navigate = useNavigate();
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
  async function createRoom() {
    if (lock.current) return;
    lock.current = true;
    setBusy(true);
    setError("");
    const roomId = pending.current ?? randomUUID();
    pending.current = roomId;
    try {
      const result = await change({
        environmentId,
        input: { projectId, roomId, change: { kind: "create" } },
      });
      if (result._tag !== "Success") {
        setError(String(squashAtomCommandFailure(result)));
        return;
      }
      await navigate({
        to: "/super-room/$roomEnvironmentId/$projectId",
        params: { roomEnvironmentId: environmentId, projectId },
        search: { roomId },
      });
      pending.current = null;
    } catch (cause) {
      setError(String(cause));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  return (
    <>
      <Button
        size="sm"
        variant="outline"
        className="pointer-events-auto"
        disabled={!supported || !allowed || busy}
        onClick={() => void createRoom()}
      >
        {gt("New group chat")}
      </Button>
      {error && <p role="alert">{error}</p>}
    </>
  );
}
