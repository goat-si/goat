// Adapted from GOAT 1 GoatBotProposalCard: the host owns proposal settlement and expiry.
import { useEffect, useRef, useState } from "react";
import { V1BotFaceAt } from "@v1/surfaces";
import type { BotProposal } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { useBotProposalsSupported } from "../host/botProposalsCapability.ts";
import { t as webTForLocale, type WebLocale } from "../i18n/index.ts";

type ResolveResult = { ok: boolean; error?: { message?: string } | null };
type Resolve = (id: string, accept: boolean) => Promise<ResolveResult>;

function ProposalCard({ proposal, resolve, locale, onResolved }: { proposal: BotProposal; resolve: Resolve; locale: WebLocale; onResolved: (accept: boolean, restoreFocus: boolean) => void }) {
  const section = useRef<HTMLElement>(null);
  const [busy, setBusy] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const t = (key: "label" | "accept" | "dismiss" | "accepting" | "dismissing" | "error" | "instructions") => webTForLocale(`botHome.proposal.${key}`, undefined, locale);
  async function submit(accept: boolean) {
    const restoreFocus = section.current?.contains(document.activeElement) === true;
    setBusy(accept); setError(null);
    try {
      const result = await resolve(proposal.proposalId, accept);
      if (!result.ok) setError(result.error?.message ?? t("error"));
      else onResolved(accept, restoreFocus && (document.activeElement === document.body || section.current?.contains(document.activeElement) === true));
    } catch (e) { setError(e instanceof Error ? e.message : t("error")); }
    finally { setBusy(null); }
  }
  return <section ref={section} aria-label={t("label")} style={{ width: "min(100%, 650px)", boxSizing: "border-box", border: "1px solid var(--goat2-border, #ddd)", borderRadius: 10, padding: 16, margin: "8px 24px", fontSize: 13 }}>
    <h3 style={{ display: "flex", alignItems: "center", gap: 8, margin: 0 }}><span data-proposal-face><V1BotFaceAt shape={proposal.face.shape} color={proposal.face.color} main={proposal.face.goat} size={32} place="list" state="idle" /></span>{proposal.name}</h3>
    <p style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{proposal.purpose}</p>
    <p style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{proposal.reason}</p>
    {proposal.instructions && <details><summary>{t("instructions")}</summary><p style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>{proposal.instructions}</p></details>}
    <div style={{ display: "flex", gap: 8 }}><button disabled={busy !== null} onClick={() => void submit(true)}>{busy === true ? t("accepting") : t("accept")}</button><button disabled={busy !== null} onClick={() => void submit(false)}>{busy === false ? t("dismissing") : t("dismiss")}</button></div>
    {error && <p role="alert">{error}</p>}
  </section>;
}

export function BotProposalDock({ supported, proposals, resolve, locale }: { supported: boolean; proposals: readonly BotProposal[]; resolve: Resolve; locale: WebLocale }) {
  const [announcement, setAnnouncement] = useState("");
  const live = useRef<HTMLDivElement>(null);
  if (!supported) return null;
  return <><div ref={live} aria-live="polite" tabIndex={-1}>{announcement}</div>{proposals.filter((p) => p.status === "pending").map((p) => <ProposalCard key={p.proposalId} proposal={p} resolve={resolve} locale={locale} onResolved={(accept, restoreFocus) => {
    setAnnouncement(webTForLocale(accept ? "botHome.proposal.accepted" : "botHome.proposal.dismissed", undefined, locale));
    if (restoreFocus) live.current?.focus();
  }} />)}</>;
}

export function ConnectedBotProposalDock({ locale }: { locale: WebLocale }) {
  const client = useClient();
  const supported = useBotProposalsSupported(client);
  const connection = useHostSelector((s) => s.connection, Object.is);
  const resets = useHostSelector((s) => s.state.cardsResets ?? 0, Object.is);
  const changes = useHostSelector((s) => s.state.botProposals, Object.is);
  const [listed, setListed] = useState<{ resets: number; proposals: BotProposal[] }>({ resets: -1, proposals: [] });
  const [error, setError] = useState<string | null>(null);
  // ratchet-allow react-effect-hooks -- reload the host proposal snapshot on capability, connection or cards reset changes, discarding stale replies
  useEffect(() => {
    let active = true;
    setError(null);
    if (supported && connection === "open") void client.command({ type: "list_bot_proposals" }).then((result) => {
      if (!active) return;
      if (!result.ok) setError(result.error?.message ?? webTForLocale("botHome.proposal.error", undefined, locale));
      else setListed({ resets, proposals: result.value?.botProposals ?? [] });
    }).catch((e: unknown) => { if (active) setError(e instanceof Error ? e.message : webTForLocale("botHome.proposal.error", undefined, locale)); });
    return () => { active = false; };
  }, [client, supported, connection, locale, resets]);
  const all = new Map((listed.resets === resets ? listed.proposals : []).map((p) => [p.proposalId, p]));
  for (const p of Object.values(changes ?? {})) all.set(p.proposalId, p);
  return <>{supported && connection === "open" && error && <p role="alert">{error}</p>}<BotProposalDock supported={supported === true && connection === "open"} proposals={[...all.values()]} resolve={(proposalId, accept) => client.command({ type: "resolve_bot_proposal", proposalId, accept })} locale={locale} /></>;
}
