import { Persistence } from "@goat2/client-runtime/platform";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { clearThreadOutboxEnvironment } from "../state/thread-outbox-removal";
import { clearComposerDraftsEnvironment } from "../state/use-composer-drafts";
import { clearThreadComposerErrorsForEnvironment } from "../state/thread-composer-error";
import { mobileThreadTriageOutboxStore } from "../state/thread-triage-outbox-storage";
import { forgetPenDirectAddrsForEnvironment } from "./penDirectAddrs";

const CLEAR_TIMEOUT_MS = 5_000;

export const layerEnvironmentOwnedDataCleanup = Layer.succeed(
  Persistence.EnvironmentOwnedDataCleanup,
  Persistence.EnvironmentOwnedDataCleanup.of({
    clear: (environmentId) => {
      const settle = (operation: string, clear: () => void | Promise<void>) =>
        Effect.tryPromise({
          try: () => Promise.resolve().then(clear),
          catch: (cause) => cause,
        }).pipe(
          Effect.timeout(CLEAR_TIMEOUT_MS),
          Effect.catch((cause) =>
            Effect.logWarning("Could not clear mobile environment-owned data.", {
              environmentId,
              operation,
              cause,
            }),
          ),
        );
      return Effect.all(
        [
          settle("outbox", () => clearThreadOutboxEnvironment(environmentId)),
          settle("drafts", () => clearComposerDraftsEnvironment(environmentId)),
          settle("bot", async () => {
            const { disposeMobileGoatBotEnvironment } =
              await import("../features/goat-bot/useMobileGoatBotSession");
            await disposeMobileGoatBotEnvironment(environmentId);
          }),
          settle("new-bot", async () => {
            const { forgetNewBotEnvironment } = await import("@goat2/client-runtime/goatBot");
            forgetNewBotEnvironment(environmentId);
          }),
          settle("composer-errors", () => clearThreadComposerErrorsForEnvironment(environmentId)),
          settle("pen-direct-addrs", () => forgetPenDirectAddrsForEnvironment(environmentId)),
          settle("pen-push", async () => {
            const { forgetPenPushEnvironment } =
              await import("../features/agent-awareness/penPushRuntime");
            await forgetPenPushEnvironment(environmentId);
          }),
          settle("offline-outbox", async () => {
            const { clearEncryptedOfflineDataForEnvironment } = await import("./revocation-wipe");
            await clearEncryptedOfflineDataForEnvironment(environmentId);
          }),
          Effect.ignore(mobileThreadTriageOutboxStore.clearEnvironment(environmentId)),
        ],
        { concurrency: "unbounded", discard: true },
      );
    },
  }),
);
