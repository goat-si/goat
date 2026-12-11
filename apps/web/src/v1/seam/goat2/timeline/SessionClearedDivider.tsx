import { useWebT } from "../../../../i18n/index.ts";

export function SessionClearedDivider({ entryId }: { readonly entryId: string }) {
  const tr = useWebT();
  const isBotReset = entryId.startsWith("session_cleared:bot_session_reset:");
  const label = tr(isBotReset ? "timeline.botSessionReset" : "timeline.contextCleared");
  return (
    <div
      role="separator"
      aria-label={label}
      data-work-entry-id={entryId}
      data-session-cleared-divider={isBotReset ? "bot_session_reset" : "user_clear"}
      className="mx-auto my-2 flex w-full max-w-(--chat-content-max-width) items-center gap-3 py-1 text-xs text-muted-foreground"
    >
      <span className="h-px flex-1 bg-border/70" />
      <span className="flex min-w-0 items-center gap-1.5 font-medium">
        <svg
          aria-hidden="true"
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          strokeLinejoin="round"
          className="size-3 shrink-0"
        >
          <path d="M3 8a5 5 0 1 0 1.4-3.5L3 6" />
          <path d="M3 2.75V6h3.25" />
        </svg>
        <span className="truncate">{label}</span>
      </span>
      <span className="h-px flex-1 bg-border/70" />
    </div>
  );
}
