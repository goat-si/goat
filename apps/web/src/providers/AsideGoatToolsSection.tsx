// Settings > Providers > Aside: what keeps GOAT's tools from Aside's agent. Once they are connected, Details says so.
import "../i18n/groups/providers.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { MONO_VALUE, useAsideMachineId } from "./AsideDiagnosticsPanel.tsx";
import { useAsideGoatTools } from "./asideDiagnosticsStore.ts";
import { INK, Section, text } from "./ui.tsx";

// Another machine may run a newer GOAT and answer with a state this one does not know.
const PROBLEMS: Partial<Record<string, WebTranslationKey>> = {
  missing: "providers.aside.goatTools.missing",
  off: "providers.aside.goatTools.off",
  no_tools: "providers.aside.goatTools.noTools",
  other_goat: "providers.aside.goatTools.otherGoat",
  wrong_address: "providers.aside.goatTools.wrongAddress",
};

export function AsideGoatToolsSection({ instanceId, config }: { readonly instanceId: string; readonly config: readonly string[] }) {
  const tr = useWebT();
  const { state, address, keyCommand } = useAsideGoatTools(instanceId, useAsideMachineId(), [...config].sort().join(","));
  const problem = state ? PROBLEMS[state] : undefined;
  if (!problem) return null;
  return (
    <Section title={tr("providers.aside.goatTools")}>
      <span role="status" style={text(13, INK)}>{tr(problem, { address: address ?? "" })}</span>
      {keyCommand && (state === "missing" || state === "other_goat") ? (
        <>
          <span style={text(13, INK)}>{tr("providers.aside.goatTools.key")}</span>
          <code style={{ ...MONO_VALUE, userSelect: "all" }}>{keyCommand}</code>
        </>
      ) : null}
    </Section>
  );
}
