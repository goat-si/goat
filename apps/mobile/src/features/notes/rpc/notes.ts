import {
  createEnvironmentRpcCommand,
  createEnvironmentSubscriptionAtomFamily,
} from "@goat2/client-runtime/state/runtime";
import { WS_METHODS } from "@goat2/contracts";
import { followNotesSessions } from "./subscription";
import { noteSubscriptionSessions } from "@goat2/client-runtime/notes/rpc";
import { Atom, AsyncResult } from "effect/reactivity";
import { connectionAtomRuntime } from "../../../connection/runtime";

import { type NotesFeed } from "../notes-model";

const readNotes = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "notes:read",
  tag: WS_METHODS.notesRead,
});

export const notesRpc = {
  list: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "notes:list",
    tag: WS_METHODS.notesList,
  }),
  read: readNotes,
  write: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "notes:write",
    tag: WS_METHODS.notesWrite,
  }),
  delete: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "notes:delete",
    tag: WS_METHODS.notesDelete,
  }),
  startWork: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "notes:start-work",
    tag: WS_METHODS.notesStartWork,
  }),
  workTargets: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "notes:work-targets",
    tag: WS_METHODS.notesWorkTargets,
  }),
  workTargetProjects: createEnvironmentRpcCommand(connectionAtomRuntime, {
    label: "notes:work-target-projects",
    tag: WS_METHODS.notesWorkTargetProjects,
  }),
  feed: (() => {
    const stream = createEnvironmentSubscriptionAtomFamily(connectionAtomRuntime, {
      label: "notes:feed",
      subscribe: (_input: {}) => followNotesSessions(noteSubscriptionSessions),
    });
    const family = Atom.family((environmentId: import("@goat2/contracts").EnvironmentId) =>
      Atom.make((get) =>
        get(readNotes.permissionAtom(environmentId))
          ? get(stream({ environmentId, input: {} }))
          : AsyncResult.initial<NotesFeed>(),
      ),
    );
    return (target: {
      readonly environmentId: import("@goat2/contracts").EnvironmentId;
      readonly input: {};
    }) => family(target.environmentId);
  })(),
};
