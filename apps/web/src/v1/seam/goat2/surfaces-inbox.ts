// @v1/surfaces/inbox: lazy subpath for lifted v1 Inbox screen, typed against surfaces-inbox.types.ts.
import type * as Api from "./surfaces-inbox.types.ts";
import { InboxScreen } from "./inbox/InboxScreen.tsx";

export const V1InboxScreen: typeof Api.V1InboxScreen = InboxScreen;
