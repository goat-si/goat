import { useEffect, useState } from "react";

import { clientCoreInBuild } from "../../../connection/client-core";
import { conversationCacheInBuild } from "../../../connection/conversation-cache";
import { goatThreadFeedLinked } from "../../../native/goatThreadFeedLinked";
import { goatThreadFeedViewRegistered } from "../../../native/goatThreadFeedView";
import type { LabsAvailability } from "./labsFeatures";

/**
 * What this build can run, asked the way each feature asks: the thread feed as threadFeedNativeGate does (module and
 * view), the GOAT Bot feed as goatBotNativeFeedView does (view), the Rust client core through clientCoreInBuild, and
 * the conversation cache through conversationCacheInBuild (loaded on first use).
 */
export function useLabsAvailability(): LabsAvailability {
  const [threadFeed] = useState(goatThreadFeedLinked);
  const [botFeed] = useState(goatThreadFeedViewRegistered);
  const [conversationCache, setConversationCache] = useState<boolean | null>(null);
  const [clientCore, setClientCore] = useState<boolean | null>(null);
  useEffect(() => {
    let mounted = true;
    void conversationCacheInBuild().then(
      (present) => {
        if (mounted) setConversationCache(present);
      },
      () => {
        if (mounted) setConversationCache(false);
      },
    );
    void clientCoreInBuild().then(
      (present) => {
        if (mounted) setClientCore(present);
      },
      () => {
        if (mounted) setClientCore(false);
      },
    );
    return () => {
      mounted = false;
    };
  }, []);
  return { threadFeed, botFeed, conversationCache, clientCore };
}
