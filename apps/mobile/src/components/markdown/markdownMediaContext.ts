import { createContext } from "react";

/** Whether the media item is currently visible on screen (high-priority loading and active video playback). */
export const ThreadMediaVisibleContext = createContext(false);

/** Use known feed width immediately; later image measurement would move already-positioned rows. */
export const MarkdownImageAvailableWidthContext = createContext(0);

/** The thread's workspace mutation id, so a host image the agent rewrites gets a fresh URL. */
export const WorkspaceMutationIdContext = createContext<string | null | undefined>(undefined);
