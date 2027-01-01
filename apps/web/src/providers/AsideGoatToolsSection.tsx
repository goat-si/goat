// Settings > Providers > Aside: what keeps GOAT's tools from Aside's agent, and the key that connects them.
import { useCopyFeedback, writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import "../i18n/groups/providers.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { MONO_VALUE, useAsideMachineId } from "./AsideDiagnosticsPanel.tsx";
import { cancelAsideGoatTools, connectAsideGoatTools, copyAsideKey, showAside, useAsideGoatTools } from "./asideDiagnosticsStore.ts";
import { Button, INK, MUTED, Row, Section, text } from "./ui.tsx";

// Another machine may run a newer GOAT and answer with a state this one does not know.
const PROBLEMS: Partial<Record<string, WebTranslationKey>> = {
  missing: "providers.aside.goatTools.missing",
  off: "providers.aside.goatTools.off",
  no_tools: "providers.aside.goatTools.noTools",
  other_goat: "providers.aside.goatTools.otherGoat",
  wrong_address: "providers.aside.goatTools.wrongAddress",
  key_refused: "providers.aside.goatTools.keyRefused",
};
const NEEDS_KEY = ["missing", "other_goat", "no_tools", "key_refused"];

// The words on Aside's own screen, which Aside shows in English.
const HELP = "https://docs.aside.com/help/connectors-and-skills#add-a-custom-mcp-server";
const ASIDE = { name: "Server name", url: "Server URL", path: "Settings > Capabilities > MCPs", add: "Add connector", transport: "Remote HTTPS", headers: "HTTP headers", done: "Add" };

function CopyRow({ label, shown, copy }: { readonly label: string; readonly shown: string; readonly copy: () => Promise<void> }) {
  const tr = useWebT();
  const { state, run } = useCopyFeedback();
  const action = tr(state === "copied" ? "providers.aside.goatTools.copied" : "providers.aside.goatTools.copy");
  return (
    <Row label={label} actions={<Button label={`${action}: ${label}`} onClick={() => run(copy)}>{action}</Button>}>
      <code style={MONO_VALUE}>{shown}</code>
    </Row>
  );
}

export function AsideGoatToolsSection({ instanceId, config }: { readonly instanceId: string; readonly config: readonly string[] }) {
  const tr = useWebT();
  const machineId = useAsideMachineId();
  const { state, address, canShow, made, step, key } = useAsideGoatTools(instanceId, machineId, [...config].sort().join(","));
  const problem = state ? PROBLEMS[state] : undefined;
  if (!problem && !made && step !== "done" && step !== "used") return null;
  const say = (words: string) => <span role="status" style={text(13, INK)}>{words}</span>;
  const name = state === "other_goat" ? "goat-2" : "goat";
  return (
    <Section title={tr("providers.aside.goatTools")}>
      {step === "done" ? say(tr("providers.aside.goatTools.done")) : problem ? say(tr(problem, { address: address ?? "" })) : null}
      {step === "closed" || step === "failed" || step === "used" ? say(tr(`providers.aside.goatTools.${step}`)) : null}
      {made ? (
        <>
          <span style={text(13, INK)}>{tr("providers.aside.goatTools.steps", ASIDE)}</span>
          <CopyRow label={ASIDE.name} shown={name} copy={() => writeClipboardText(name)} />
          <CopyRow label={ASIDE.url} shown={address ?? ""} copy={() => writeClipboardText(address ?? "")} />
          <CopyRow label={ASIDE.headers} shown="Authorization=Bearer ••••••••" copy={() => copyAsideKey(made.header)} />
          <span style={text(12, MUTED)}>{tr("providers.aside.goatTools.secret")}</span>
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
            {canShow ? <Button primary onClick={() => void showAside(key)}>{tr("providers.aside.goatTools.show")}</Button> : null}
            <Button onClick={() => void cancelAsideGoatTools(key)}>{tr("providers.aside.goatTools.cancel")}</Button>
            <a href={HELP} target="_blank" rel="noreferrer" style={text(12, MUTED)}>{tr("providers.aside.goatTools.help")}</a>
          </div>
        </>
      ) : state && NEEDS_KEY.includes(state) && step !== "done" ? (
        machineId ? (
          <span style={text(12, MUTED)}>{tr("providers.aside.goatTools.elsewhere")}</span>
        ) : (
          <div style={{ display: "flex" }}>
            <Button primary disabled={step === "making"} onClick={() => void connectAsideGoatTools(key)}>{tr("providers.aside.goatTools.connect")}</Button>
          </div>
        )
      ) : null}
    </Section>
  );
}
