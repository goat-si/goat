import type { OrchestrationV2TurnItem } from "@goat/contracts";

type TranslateProviderLabel = (message: string, values?: { progress: string }) => string;

// The feed projection has no UI locale. Keep its source label for indexing and older callers.
const sourceLabel: TranslateProviderLabel = (message, values) =>
  values ? message.replace("{progress}", values.progress) : message;

/** One provider error row: a retry shows its chain state, a plain failure its message. */
export function providerErrorPresentation(
  item: Extract<OrchestrationV2TurnItem, { readonly type: "error" }>,
  gt: TranslateProviderLabel = sourceLabel,
): { readonly label: string; readonly detail: string } {
  if (item.retry === undefined) {
    // The server also writes the generic English title into persisted error items.
    const title = item.title?.trim();
    return {
      label:
        item.failure.class === "usage_limit"
          ? gt("Usage limit reached")
          : title && title !== "Provider error"
            ? title
            : gt("Provider error"),
      detail: item.failure.message,
    };
  }
  const progress =
    item.retry.maxAttempts === null
      ? `${item.retry.attempt}`
      : `${item.retry.attempt}/${item.retry.maxAttempts}`;
  const label =
    item.status === "running"
      ? gt("Retrying provider ({progress})", { progress })
      : item.status === "completed"
        ? gt("Provider recovered ({progress} retries)", { progress })
        : item.status === "failed"
          ? item.failure.class === "usage_limit"
            ? gt("Usage limit reached after {progress} retries", { progress })
            : gt("Provider error after {progress} retries", { progress })
          : gt("Provider retry stopped ({progress})", { progress });
  const retryDelay =
    item.status === "running" && item.retry.retryDelayMs !== null && item.retry.retryDelayMs > 0
      ? item.retry.retryDelayMs < 1_000
        ? ` Retrying in ${item.retry.retryDelayMs}ms.`
        : ` Retrying in ${(item.retry.retryDelayMs / 1_000).toFixed(1).replace(/\.0$/u, "")}s.`
      : "";
  return {
    label,
    detail: `${item.failure.message}${retryDelay}`,
  };
}
