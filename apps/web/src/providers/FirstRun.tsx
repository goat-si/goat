// First run (board 2LEV-2): no providers added yet. Lists what GOAT found on this Mac with one-click Add.
import "../i18n/groups/providers.ts";
import type { ServerProviderEntry } from "./wire.ts";
import { useAction, useProviderCall } from "./context.tsx";
import { detected, detectedLine, enableBody, titleParts, unchecked, iconOf } from "./view.ts";
import { Button, ErrorLine, INK, Logo, MUTED, text } from "./ui.tsx";
import { toastManager } from "../components/ui/toast.tsx";
import { localizeHostError } from "../i18n/hostErrors";
import { useWebT } from "../i18n/index.ts";

export function FirstRun({ entries, keptOff, hidden, onAdded, onBrowse }: { entries: ServerProviderEntry[]; keptOff: string[]; hidden: string[]; onAdded: (instanceId: string) => void; onBrowse: () => void }) {
  const tr = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const found = detected(entries, keptOff, hidden);
  const notChecked = unchecked(entries, keptOff, hidden).length > 0;
  const add = async (list: ServerProviderEntry[]) => {
    const head = list[0];
    if (head === undefined) return;
    await act.run(list.length > 1 ? "all" : head.instanceId, async () => {
      let first: string | null = null;
      const refused: Array<{ readonly name: string; readonly reason: string }> = [];
      for (const e of list) {
        try {
          await call("goat2.setProviderInstance", enableBody(e));
          if (first === null) first = e.instanceId;
        } catch (error) {
          refused.push({ name: titleParts(e).name, reason: error instanceof Error ? error.message : String(error) });
        }
      }
      if (first === null) throw new Error(refused[0]?.reason);
      // The page leaves for the first one added, so what was refused is said outside it.
      for (const { name, reason } of refused) toastManager.add({ type: "error", title: tr("providers.firstRun.addFailed", { name }), description: localizeHostError(reason) });
      onAdded(first);
    });
  };
  const recheck = () => act.run("recheck", () => call("server.refreshProviders", {}));
  return (
    <div data-provider-first-run="" style={{ display: "flex", flexDirection: "column", alignItems: "center", width: "100%", paddingTop: "clamp(28px, 8vh, 96px)", paddingBottom: 32, paddingInline: 24, boxSizing: "border-box" }}>
      <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{tr("providers.firstRun.title")}</h1>
      <div style={{ ...text(14, MUTED), marginTop: 8, maxWidth: 420, textAlign: "center" }}>
        {tr(found.length > 0 ? "providers.firstRun.introFound" : notChecked ? "providers.firstRun.introUnchecked" : "providers.firstRun.introNone")}
      </div>
      {found.length > 0 ? (
        <div style={{ marginTop: 24, width: "100%", maxWidth: 556, borderRadius: "var(--radius-control)", boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column" }}>
          {found.map((e, n) => (
            <div key={e.instanceId} style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 12, padding: "14px 16px", ...(n > 0 ? { borderTop: "1px solid var(--goat2-line, #F0F0F0)" } : {}) }}>
              <Logo icon={iconOf(e)} tile={32} />
              <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2 }}>
                <div style={text(14, INK, 600)}>{titleParts(e).name}</div>
                <div style={text(12, MUTED)}>{detectedLine(e)}</div>
              </div>
              <Button primary={n === 0} onClick={() => void add([e])} disabled={act.busy !== null}>{tr("providers.action.add")}</Button>
            </div>
          ))}
        </div>
      ) : null}
      <ErrorLine error={act.error} />
      <div style={{ display: "flex", gap: 8, marginTop: 18 }}>
        {found.length > 1 ? <Button primary onClick={() => void add(found)} disabled={act.busy !== null}>{tr("providers.firstRun.addAll", { count: found.length })}</Button> : null}
        <Button onClick={onBrowse}>{tr("providers.firstRun.browse")}</Button>
        {found.length === 0 ? <Button onClick={() => void recheck()} disabled={act.busy !== null}>{tr(act.busy === "recheck" ? "providers.action.checking" : "welcome.providers.recheck")}</Button> : null}
      </div>
    </div>
  );
}
