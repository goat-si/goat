// Shared by the Threads route and the split column in Bots. A split column
// needs the composer and side chat without loading the thread sidebar.
import type * as Api from "./surfaces.types.ts";
import { NewThreadHero as Hero, useNewThreadTarget as useNewTarget } from "./NewThreadHero.tsx";
import * as SideChat from "./sideChat/sideChatPort.ts";

export const NewThreadHero: typeof Api.NewThreadHero = Hero;
export const useNewThreadTarget: typeof Api.useNewThreadTarget = useNewTarget;
export { NewThreadToolbar } from "./NewThreadToolbar.tsx";
export const sideChat: typeof Api.sideChat = {
  ...SideChat,
  get sideChatShortcutLabel() {
    return SideChat.getSideChatShortcutLabel();
  },
};
