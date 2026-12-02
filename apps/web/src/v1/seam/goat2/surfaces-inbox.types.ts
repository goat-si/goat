// @v1/surfaces/inbox type declarations: lazy subpath for lifted v1 Inbox screen.
import type { ComponentType } from "react";

/** The inbox list; an item opens its thread (where the dock answers it, structure/70). */
export declare const V1InboxScreen: ComponentType<{
  readonly onOpenThread: (threadId: string) => void;
}>;
