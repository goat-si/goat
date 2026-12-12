import { useEffect, useState } from "react";

import { conversationCacheInBuild } from "../../../connection/conversation-cache";
import { goatBotNativeFeedViewAvailable } from "../../goat-bot/goatBotNativeFeedView";
import { threadFeedNativeLinked } from "../../threads/threadFeedNativeGate";
import type { LabsAvailability } from "./labsFeatures";

/**
 * What this build can run, asked the way each feature asks: the thread feed through threadFeedNativeGate, the GOAT Bot
 * feed through goatBotNativeFeedView, the conversation cache through conversationCacheInBuild (loaded on first use).
 */
export function useLabsAvailability(): LabsAvailability {
  const [threadFeed] = useState(threadFeedNativeLinked);
  const [botFeed] = useState(goatBotNativeFeedViewAvailable);
  const [conversationCache, setConversationCache] = useState<boolean | null>(null);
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
    return () => {
      mounted = false;
    };
  }, []);
  return { threadFeed, botFeed, conversationCache, clientCoreReader: false };
}
