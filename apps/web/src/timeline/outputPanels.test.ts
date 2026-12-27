import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { withClientRuntimeImports } from "./testing/clientRuntimeImports.ts";
import { withEnglishInCode } from "./testing/interfaceWords.ts";

// Lane F (owner P1 2026-12-01; recorded in scripts/v1-lift.d/timeline_render.txt): v1's two output panels render a failed
// read through seam OutputLoadError. Without the import and the one changed line, each lifted file is v1's byte for byte.
const IMPORT = 'import { OutputLoadError } from "./OutputLoadError";\n';
// Checkpoint safety (rescue port of 781fad223c, docs/PROVENANCE.md): the inspector's ready-checkpoint "Roll back" button
// renders through seam CheckpointRollbackButton (one import + one block), which also shows it inert while checkpoints load or fail.
const ROLLBACK_IMPORT = 'import { CheckpointRollbackButton } from "./CheckpointRollbackButton";\n';
const ROLLBACK_ADAPTED = '          {props.onRollbackCheckpoint ? <CheckpointRollbackButton ready={support.checkpoint?.status === "ready"} sourceThreadId={props.projectedItem.sourceThreadId} onRollback={() => props.onRollbackCheckpoint?.({ checkpointId: item.checkpointId, scopeId: item.scopeId })} /> : null}\n';
const ROLLBACK_ORIGINAL = [
  '          {props.onRollbackCheckpoint && support.checkpoint?.status === "ready" ? (',
  "            <Button",
  '              size="xs"',
  '              variant="outline"',
  "              onClick={() =>",
  "                props.onRollbackCheckpoint?.({",
  "                  checkpointId: item.checkpointId,",
  "                  scopeId: item.scopeId,",
  "                })",
  "              }",
  "            >",
  '              <RotateCcwIcon className="size-3" />',
  "              Roll back",
  "            </Button>",
  "          ) : null}",
  "",
].join("\n");
const FILES = [
  { file: "CommandOutputPanel.tsx", v1: "26cbb02cd6e7ca2e49c04751bd8f5613bcb27aa625ad6ff26bf9a466ef86d223",
    adapted: "    if (error) return <OutputLoadError error={error} />;", original: "    if (error) return <div className=\"text-destructive\">Couldn&apos;t load output: {error}</div>;" },
  { file: "V2ItemInspector.tsx", v1: "34ff28f886d9ebed06316e07220c460ace7d36a96d16e9d35bf1e56ca62342f5",
    adapted: "    <OutputLoadError error={props.error} />", original: "    <div className=\"text-destructive\">Couldn&apos;t load output: {props.error}</div>" },
];

// Stage 3 PR-4 renamed the lifted packages' specifiers @goat/<pkg> -> @goat2/<pkg> (packages/v1 moved to packages/). The modules the web alone used left
// @goat2/shared (devlog 2026-12-27-web-v1-debt-shared-modules); map them back before
// comparing with the GOAT 1 bytes.
const undoPackageRename = (source: string) =>
  source
    .replaceAll('"../../lib/terminalOutput.ts"', '"@goat2/shared/terminalOutput"')
    .replaceAll(
      'import { dynamicToolTitle } from "@goat2/client/runtime/shared/toolActivity";\nimport { isJavaScriptReplTool } from "@goat2/client/runtime/shared/toolSurface";',
      'import { dynamicToolTitle, isJavaScriptReplTool } from "@goat2/shared/toolActivity";',
    )
    .replace(/(["'])@goat2\/(contracts|shared|client-runtime|pen-protocol)(?=["'/])/g, "$1@goat/$2");

describe("v1 output panels: OutputLoadError (recorded adaptation)", () => {
  for (const f of FILES) {
    it(f.file + " is v1's byte for byte without the adaptation", () => {
      let source = withClientRuntimeImports(f.file, withEnglishInCode(f.file, readFileSync(fileURLToPath(new URL("../components/chat/" + f.file, import.meta.url)), "utf8")));
      expect(source.split(IMPORT).length - 1).toBe(1);
      expect(source.split(f.adapted).length - 1).toBe(1);
      source = source.replace(IMPORT, () => "").replace(f.adapted, () => f.original);
      const undo = (changed: string, original: string) => {
        expect(source.split(changed).length - 1).toBe(1);
        source = source.replace(changed, () => original);
      };
      undo('import { useWebT } from "../../i18n/index";\nimport { capToolOutput } from "./toolOutputDisplayCap";\n', "");
      if (f.file === "CommandOutputPanel.tsx") {
        undo('  const t = useWebT();\n', "");
        undo('  const display = capToolOutput(text);\n  const spans = terminalOutputSpans(display.text,', '  const spans = terminalOutputSpans(text,');
        undo('      {display.truncated ? <div className="pe-7 text-muted-foreground italic">{t("chat.outputDisplayTruncated", { size: display.totalBytes })}</div> : null}\n', "");
        // #6412 (web config slicing & layout-thrash fix): subscribe to the single environment config without forge-linking churn and skip auto-scroll layout reads when empty or text is unchanged.
        undo('import { useServerConfig } from "../../state/entities";\n', 'import { useServerConfigs } from "../../state/entities";\n');
        undo(
          '    useServerConfig(environmentId, { trackForgeLinking: false })?.environment.capabilities\n      .commandOutputStreaming === true',
          '    useServerConfigs().get(environmentId)?.environment.capabilities.commandOutputStreaming === true',
        );
        undo(
          '  useLayoutEffect(() => {\n    if (text.length === 0) return;\n    const element = scrollRef.current;\n    if (element && followRef.current) element.scrollTop = element.scrollHeight;\n  }, [text]);',
          '  useLayoutEffect(() => {\n    const element = scrollRef.current;\n    if (element && followRef.current) element.scrollTop = element.scrollHeight;\n  });',
        );
      } else {
        undo('  const t = useWebT();\n  const display = props.output ? capToolOutput(props.output) : null;\n  const notice = display?.truncated ? <div className="pe-7 text-muted-foreground italic">{t("chat.outputDisplayTruncated", { size: display.totalBytes })}</div> : null;\n', "");
        undo('        {notice}\n        <div className="scroll-edge-fade max-h-48 overflow-auto pe-7 text-foreground/80">\n          {display?.text}\n', '        <div className="scroll-edge-fade max-h-48 overflow-auto pe-7 text-foreground/80">\n          {props.output}\n');
        // A capped output renders only its tail, so the full-height view gains the compact view's Copy.
        undo(
          '    ) : display?.truncated ? (\n      // Only the tail renders, so the whole output stays reachable through Copy.\n      <CopyRegion text={props.output} label="Copy output">\n        {notice}\n        <div className="max-h-80 overflow-auto pe-7 text-muted-foreground">{display.text}</div>\n      </CopyRegion>\n',
          "",
        );
        // Memory sweep wave 3: a tool's input and a failed edit's error are capped as its output is, with a notice and Copy.
        undo("  copyable = true,\n", "");
        undo("  /** False inside a CopyRegion, which already copies the whole value. */\n  readonly copyable?: boolean;\n", "");
        undo(
          '  const t = useWebT();\n  const whole = typeof value === "string" ? value : JSON.stringify(value, null, 2);\n  if (!whole) return null;\n  const { text, totalBytes, truncated } = capToolOutput(whole);\n  const isJson = highlightJson && !truncated && isJsonText(text);\n  const shown = (\n',
          '  const text = typeof value === "string" ? value : JSON.stringify(value, null, 2);\n  const isJson = highlightJson && isJsonText(text);\n  if (!text) return null;\n  return (\n',
        );
        const cappedFrom = source.indexOf("  if (!truncated) return shown;\n");
        const cappedTo = source.indexOf("function useFetchedTurnItem(");
        expect(cappedFrom).toBeGreaterThan(0);
        source = source.slice(0, cappedFrom) + "}\n\n" + source.slice(cappedTo);
        undo(' language="typescript" copyable={false} />', ' language="typescript" />');
        undo(" highlightJson copyable={false} />", " highlightJson />");
        undo("<InputValue value={value} />", "value");
        undo("  const shownCommand = command === null ? null : capToolOutput(command);\n", "");
        undo("            {shownCommand?.truncated ? <TruncatedNotice size={shownCommand.totalBytes} /> : null}\n", "");
        undo("command={shownCommand?.truncated ? shownCommand.text : command}", "command={command}");
      }
      if (f.file === "V2ItemInspector.tsx") {
        expect(source.split(ROLLBACK_IMPORT).length - 1).toBe(1);
        expect(source.split(ROLLBACK_ADAPTED).length - 1).toBe(1);
        source = source.replace(ROLLBACK_IMPORT, () => "").replace(ROLLBACK_ADAPTED, () => ROLLBACK_ORIGINAL);
        // P14-6 idle reclaim (docs/PROVENANCE.md): the syntax tokens hold the shared highlighter while mounted.
        undo(
          'import { getSyntaxHighlighterPromise, useSyntaxHighlighterLease } from "../../lib/syntaxHighlighting";',
          'import { getSyntaxHighlighterPromise } from "../../lib/syntaxHighlighting";',
        );
        undo("  useSyntaxHighlighterLease();\n", "");
      }
      expect(createHash("sha256").update(undoPackageRename(source)).digest("hex")).toBe(f.v1);
    });
  }
});
