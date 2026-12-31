// The card of one open handoff, for the composer dock and the Inbox: the sign-in card for an external MCP server, the card
// for a CAPTCHA, else the generic one. A sign-in has no Mark complete, because only the finished sign-in completes it.
import type { MachineRef } from "@goat2/contracts-rs";
import { HandoffCard, type HandoffResolveAction } from "../components/chat/HandoffCard.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useWebT } from "../i18n/index.ts";
import { DockCaptchaCard } from "./deferredCaptchaCard.tsx";
import { McpSignInCard } from "./deferredMcpSignInCard.tsx";
import { mcpSignInTarget, toDockHandoff } from "./dockItems.ts";
import type { Goat2DockHandoffEntry } from "./requests.ts";

export interface DockHandoffCardProps {
  readonly threadId: string;
  readonly entry: Goat2DockHandoffEntry;
  readonly machine: MachineRef | undefined;
  readonly disabled: boolean;
  readonly onResolve: (outcome: HandoffResolveAction) => Promise<void>;
  readonly onTakeOver?: (() => Promise<void>) | undefined;
}

export function DockHandoffCard({ threadId, entry, machine, disabled, onResolve, onTakeOver }: DockHandoffCardProps) {
  const t = useWebT();
  const signIn = mcpSignInTarget(entry);
  if (signIn) {
    return <McpSignInCard target={signIn} machine={machine} disabled={disabled} onDismiss={() => onResolve("cancel")} />;
  }
  if (entry.handoff.need === "captcha" && entry.handoff.target.kind === "browser") {
    return <DockCaptchaCard {...{ threadId, entry, machine, disabled, onResolve, onTakeOver }} />;
  }
  return (
    <HandoffCard
      environmentId={GOAT2_ENVIRONMENT_ID}
      handoff={toDockHandoff(threadId, entry, t("dock.handoff.header"))}
      inherited={false}
      layout="dock"
      offline={disabled}
      location={entry.handoff.location}
      {...(onTakeOver ? { onTakeOver } : {})}
      onResolve={onResolve}
    />
  );
}
