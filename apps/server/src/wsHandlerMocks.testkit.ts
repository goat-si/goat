import * as Layer from "effect/Layer";

import { channelBotWorkMocks } from "./channels/testkit/channelBotWorkMocks.ts";
import { ThreadForkWorkspaceService } from "./orchestration-v2/goat/ThreadForkWorkspace.ts";
import * as ThreadCommandExecutor from "./orchestration-v2/ThreadCommandExecutor.ts";
import * as ThreadHistoryArchive from "./orchestration-v2/ThreadHistoryArchive.ts";

/** Empty services behind the handler modules ws.ts spreads, for tests that only assemble ws.ts. */
export const wsHandlerMocks = Layer.mergeAll(
  channelBotWorkMocks,
  ThreadCommandExecutor.layer,
  Layer.mock(ThreadHistoryArchive.ThreadHistoryArchive)({}),
  Layer.mock(ThreadForkWorkspaceService)({}),
);
