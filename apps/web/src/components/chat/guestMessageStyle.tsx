/** Bubble classes for a guest's message. A pending one has a dashed edge and no fill. */
import "../../i18n/groups/threadView.ts";
import { useWebT } from "../../i18n/index.ts";
export function guestBubbleClassName(pending: boolean): string {
  return pending ? "border border-dashed border-guest/50 bg-transparent" : "bg-guest-surface";
}

/** The guest's name above their message, where "Sent by GOAT" sits for server messages. */
export function GuestMessageName({ name }: { readonly name: string }) {
  const t = useWebT();
  return (
    <p className="me-1 text-[length:max(12px,0.75rem)] text-guest-foreground">
      {name}
      <span className="sr-only"> {t("threadView.guestTag")}</span>
    </p>
  );
}
