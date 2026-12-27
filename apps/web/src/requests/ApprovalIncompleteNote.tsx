// Under an approval whose text may not be all of it: says so and reads the whole request. The dock gives the way to read it.
import { createContext, use, useState } from "react";
import { InlineButton } from "../components/ui/button.tsx";
import { useWebT } from "../i18n/index.ts";
import type { ThreadPendingApproval } from "../lib/threadRequests.ts";
import type { useWholeRequest } from "./useWholeRequest.ts";

export const LoadWholeRequestContext = createContext<Pick<ReturnType<typeof useWholeRequest>, "load" | "noMore"> | null>(null);

export function ApprovalIncompleteNote({ approval }: { readonly approval: ThreadPendingApproval }) {
  const t = useWebT();
  const whole = use(LoadWholeRequestContext);
  const [state, setState] = useState<"idle" | "loading" | "failed">("idle");
  if (!approval.incomplete) return null;
  const read = async () => {
    if (!whole || state === "loading") return;
    setState("loading");
    setState((await whole.load(approval.requestId)) ? "idle" : "failed");
  };
  return (
    <span data-approval-incomplete="" className="flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
      <span className="min-w-0">{t("dock.approval.incomplete")}</span>
      {whole && approval.incomplete === "loadable" && !whole.noMore.has(approval.requestId) ? (
        <InlineButton disabled={state === "loading"} onClick={() => void read()}>
          {t("dock.approval.loadWhole")}
        </InlineButton>
      ) : null}
      {state === "failed" ? <span role="alert">{t("chat.itemLoadFailed")}</span> : null}
    </span>
  );
}
