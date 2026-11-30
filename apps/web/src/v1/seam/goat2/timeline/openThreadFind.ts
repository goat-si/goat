import { ThreadId } from "@goat/contracts";
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import { openThreadFind } from "../../../components/chat/threadFindStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

export function openThreadFindForId(id: string): void {
  openThreadFind(scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(id))));
}
