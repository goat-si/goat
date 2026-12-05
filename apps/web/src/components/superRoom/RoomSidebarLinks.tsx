import { Tooltip, TooltipTrigger, TooltipPopup } from "../ui/tooltip";
import { roomDisplayName, roomErrorText } from "./roomText";
import { useEffect, useState } from "react";
import { AuthOrchestrationOperateScope } from "@goat/contracts";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import { useEnvironmentsWithScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { toastManager } from "../ui/toast";
import { readRoom, changeRoom } from "./roomCommands";
import * as Schema from "effect/Schema";
import type { ReactNode } from "react";
import { readLocalStorageValue } from "../../hooks/useLocalStorage";
import { updateClientSettingsWith, useClientSettings } from "../../hooks/useSettings";
import { writeTextToClipboard } from "../../hooks/useCopyToClipboard";
import { randomUUID } from "../../lib/utils";
import { downloadRoom, roomMarkdown } from "./exportRoom";
import { Link, useNavigate } from "@tanstack/react-router";
import { useGT } from "gt-react";
import {
  ArrowRightIcon,
  PencilIcon,
  SquarePenIcon,
  CopyIcon,
  DownloadIcon,
  ArchiveIcon,
  ArchiveXIcon,
  PinIcon,
  MessagesSquareIcon,
} from "../solar";
import { ActionContextMenu } from "../ui/ActionContextMenu";
import { useProjects } from "../../state/entities";
import { useSuperRooms } from "./roomDirectory";

const pinnedSchema = Schema.Array(Schema.String);
const noPins: readonly string[] = [];
const roomKey = (r: { environmentId: string; projectId: string; roomId?: string | undefined }) =>
  JSON.stringify([r.environmentId, r.projectId, r.roomId]);

export function RoomSidebarLinks({
  scope,
  query = "",
}: {
  scope?: ReadonlySet<string> | null;
  query?: string;
}) {
  const gt = useGT();
  const read = useAtomCommand(readRoom, { reportFailure: false });
  const runChange = useAtomCommand(changeRoom, { reportFailure: false });
  const change: typeof runChange = async (request) => {
    const result = await runChange(request);
    if (result._tag !== "Success") {
      toastManager.add({
        type: "error",
        title: gt("Super room"),
        description: roomErrorText(gt, String(squashAtomCommandFailure(result))),
      });
    }
    return result;
  };
  const [editing, setEditing] = useState<{ key: string; value: string } | null>(null);
  const projects = useProjects();
  const navigate = useNavigate();
  const savedPins = useClientSettings((settings) => settings.superRoomPins);
  const [legacyPins] = useState(() =>
    readLocalStorageValue("goat.superRoom.pinned", noPins, pinnedSchema),
  );
  const pins = savedPins ?? legacyPins;
  // Import once. An explicitly empty list means the user has unpinned every room.
  // oxlint-disable-next-line goat/react-effect-budget -- Migrate locally stored pins when persisted client settings become available.
  useEffect(() => {
    if (savedPins === undefined && legacyPins.length)
      void updateClientSettingsWith((current) =>
        current.superRoomPins === undefined ? { ...current, superRoomPins: legacyPins } : current,
      );
  }, [legacyPins, savedPins]);
  const order = new Map(pins.map((key, index) => [key, index]));
  const archivedRows: ReactNode[] = [];
  const activeRows: ReactNode[] = [];
  const rooms = useSuperRooms().toSorted(
    (a, b) => (order.get(roomKey(a)) ?? pins.length) - (order.get(roomKey(b)) ?? pins.length),
  );
  const manageableEnvironments = useEnvironmentsWithScope(rooms, AuthOrchestrationOperateScope);
  for (const room of rooms) {
    const { environmentId, projectId, roomId, title, archived } = room;
    const rows = archived ? archivedRows : activeRows;
    const project = projects.find((p) => p.environmentId === environmentId && p.id === projectId);
    if (!project || (scope && !scope.has(environmentId + ":" + projectId))) continue;
    const key = roomKey(room);
    const pinned = order.has(key);
    const target = { projectId, ...(roomId ? { roomId } : {}) };
    const name = roomDisplayName(gt, room, project);
    if (!name.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())) continue;
    if (editing?.key === key) {
      rows.push(
        <div key={key} className="mx-1 px-2 py-1">
          <input
            aria-label={gt("Rename {name}", { name })}
            autoFocus
            maxLength={120}
            value={editing.value}
            onFocus={(e) => e.currentTarget.select()}
            onChange={(e) => setEditing({ key, value: e.target.value })}
            onKeyDown={async (e) => {
              if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
              if (e.key === "Escape") {
                e.preventDefault();
                setEditing(null);
                return;
              }
              if (e.key !== "Enter" || e.repeat) return;
              e.preventDefault();
              const value = editing.value.trim();
              if (!value) return;
              const result = await change({
                environmentId,
                input: { ...target, change: { kind: "rename", title: value } },
              });
              if (result._tag === "Success")
                setEditing((current) => (current?.key === key ? null : current));
            }}
            className="w-full rounded-md border border-input bg-background px-2 py-1 text-sm"
          />
        </div>,
      );
      continue;
    }
    const canManage = manageableEnvironments.has(environmentId);
    const openRoom = (id: string | undefined) =>
      navigate({
        to: "/super-room/$roomEnvironmentId/$projectId",
        params: { roomEnvironmentId: environmentId, projectId },
        search: id ? { roomId: id } : {},
      });
    const share = async (action: "copy" | "export") => {
      try {
        const markdown = await roomMarkdown(name, gt("You"), async (before) => {
          const result = await read({
            environmentId,
            input: { ...target, ...(before === undefined ? {} : { before }) },
          });
          if (result._tag !== "Success") throw squashAtomCommandFailure(result);
          return result.value;
        });
        if (action === "copy") await writeTextToClipboard(markdown);
        else downloadRoom(name, markdown);
      } catch (error) {
        toastManager.add({
          type: "error",
          title: action === "copy" ? gt("Copy conversation") : gt("Export file"),
          description: roomErrorText(gt, String(error)),
        });
      }
    };
    rows.push(
      <ActionContextMenu
        key={key}
        label={name}
        trigger={
          <Link
            search={roomId ? { roomId } : {}}
            activeOptions={{ exact: true, includeSearch: true }}
            to="/super-room/$roomEnvironmentId/$projectId"
            params={{ roomEnvironmentId: environmentId, projectId }}
            activeProps={{
              "aria-current": "page",
              className: "bg-sidebar-row-selected font-semibold",
            }}
            className="mx-1 flex select-none min-h-9 items-center gap-2 rounded-md px-2 text-sm font-medium hover:bg-sidebar-row-hover"
          >
            <MessagesSquareIcon className="size-4 shrink-0" aria-hidden="true" />
            <Tooltip>
              <TooltipTrigger render={<span className="min-w-0 truncate" />}>{name}</TooltipTrigger>
              <TooltipPopup>{name}</TooltipPopup>
            </Tooltip>
            {pinned && !archived && (
              <PinIcon
                aria-hidden="true"
                className="ms-auto size-3 shrink-0 text-muted-foreground"
              />
            )}
          </Link>
        }
        groups={[
          [
            {
              id: "open",
              label: gt("Open"),
              icon: <ArrowRightIcon />,
              onSelect: () => void openRoom(roomId),
            },
            ...(!archived
              ? [
                  {
                    id: "pin",
                    label: pinned ? gt("Unpin") : gt("Pin"),
                    icon: <PinIcon />,
                    onSelect: () => {
                      void updateClientSettingsWith((current) => {
                        const list = current.superRoomPins ?? legacyPins;
                        return {
                          ...current,
                          superRoomPins: pinned
                            ? list.filter((k) => k !== key)
                            : [key, ...list.filter((k) => k !== key)],
                        };
                      });
                    },
                  },
                ]
              : []),
            ...(title !== undefined && canManage
              ? [
                  {
                    id: "rename",
                    label: gt("Rename {name}", { name: gt("Super room") }),
                    icon: <PencilIcon />,
                    onSelect: () => setEditing({ key, value: name }),
                  },
                ]
              : []),
            ...(archived !== undefined && canManage
              ? [
                  {
                    id: "duplicate",
                    label: gt("New chat with same members"),
                    icon: <SquarePenIcon />,
                    onSelect: async () => {
                      const destination = randomUUID();
                      const result = await change({
                        environmentId,
                        input: { ...target, change: { kind: "duplicate", destination } },
                      });
                      if (result._tag === "Success") await openRoom(destination);
                    },
                  },
                ]
              : []),
          ],
          [
            {
              id: "copy",
              label: gt("Copy conversation"),
              icon: <CopyIcon />,
              onSelect: () => void share("copy"),
            },
            {
              id: "export",
              label: gt("Export file (.md)"),
              icon: <DownloadIcon />,
              onSelect: () => void share("export"),
            },
          ],
          archived !== undefined && canManage
            ? [
                {
                  id: "archive",
                  label: archived ? gt("Unarchive") : gt("Archive"),
                  icon: archived ? <ArchiveXIcon /> : <ArchiveIcon />,
                  onSelect: () =>
                    void change({
                      environmentId,
                      input: { ...target, change: { kind: "archive", archived: !archived } },
                    }),
                },
              ]
            : [],
        ]}
      />,
    );
  }
  if (!activeRows.length && !archivedRows.length) return null;
  return (
    <div className="mb-2 flex min-w-0 flex-col gap-1">
      {activeRows}
      {archivedRows.length > 0 && (
        <details className="mx-1">
          <summary className="cursor-pointer rounded px-2 py-1 text-xs text-muted-foreground">
            {gt("Archived group chats ({count})", { count: archivedRows.length })}
          </summary>
          <div className="mt-1 flex min-w-0 flex-col gap-1">{archivedRows}</div>
        </details>
      )}
    </div>
  );
}
