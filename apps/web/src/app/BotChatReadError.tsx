// Above a bot chat whose log could not be read: why, and Retry (threads/ThreadReadError.tsx).
import { useHostContext } from "../host/HostProvider.tsx";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { ThreadReadError } from "../threads/ThreadReadError.tsx";

export function BotChatReadError({ threadId, error }: { readonly threadId: string; readonly error: string | null | undefined }) {
  const webT = useWebT();
  const { client } = useHostContext();
  return error ? <ThreadReadError onRetry={() => client.retryThreadView(threadId)}>{webT("botChat.readFailed", { reason: localizeHostError(error) })}</ThreadReadError> : null;
}
