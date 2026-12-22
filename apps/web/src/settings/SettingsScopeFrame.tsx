// Which machine this Settings page changes, always in view (DESIGN.md §6.2 SettingsScopeBar): nothing extra for this
// machine, a four-sided frame and a bar with one click back for another machine, a neutral bar for all environments.
// The bar sits above the page, which scrolls inside itself, so it needs no sticky positioning.
import { useRef, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { SettingsFleetSvg, SettingsMachinesSvg } from "./settingsNavIcons.tsx";
import { useSettingsMachineScope, type SettingsMachineScopeContextValue } from "./settingsScope.tsx";

export type SettingsScopeTone = "local" | "remote" | "all" | "unavailable";

/** Pages and tabs that also hold rows saved on this device, next to the selected machine's rows. */
const MIXED_PAGES: ReadonlySet<string> = new Set([
  "/settings/general#general",
  "/settings/general#notifications",
  "/settings/browser",
]);

export function settingsScopeTone(ctx: SettingsMachineScopeContextValue | null): SettingsScopeTone {
  if (!ctx || ctx.deviceOnly) return "local";
  if (ctx.scope.kind === "unavailable") return "unavailable";
  if (ctx.scope.kind === "all") return ctx.visible ? "all" : "local";
  return ctx.scope.kind === "environment" && !ctx.scope.isLocal ? "remote" : "local";
}

/** What selects this machine. It names the machine, because an empty selection can mean all environments or the pooled
 * hub; only a host without remote settings reads an empty selection as this machine. Null when neither is certain. */
export function settingsScopeReturnTarget(
  ctx: SettingsMachineScopeContextValue,
): { readonly nodeId: string | null; readonly name: string | null } | null {
  const local = ctx.machines.find((machine) => machine.isLocal);
  if (local) return { nodeId: local.nodeId, name: local.name };
  return ctx.remoteSettingsSupported === false ? { nodeId: null, name: null } : null;
}

export function SettingsScopeFrame({ children }: { readonly children: ReactNode }) {
  const ctx = useSettingsMachineScope();
  const webT = useWebT();
  const frameRef = useRef<HTMLDivElement | null>(null);
  const tone = settingsScopeTone(ctx);
  return (
    <div
      ref={frameRef}
      role="group"
      aria-label={webT("settings.scope.triggerAria", { machine: ctx?.scope.label ?? webT("settings.scope.thisMachine") })}
      tabIndex={-1}
      data-settings-scope-frame={tone}
    >
      {ctx && tone !== "local" ? (
        <SettingsScopeBar
          ctx={ctx}
          tone={tone}
          // The button leaves with the bar, so keyboard focus moves to the frame, which names the machine now shown.
          onReturned={() => frameRef.current?.focus({ preventScroll: true })}
        />
      ) : null}
      {children}
    </div>
  );
}

function SettingsScopeBar({
  ctx,
  tone,
  onReturned,
}: {
  readonly ctx: SettingsMachineScopeContextValue;
  readonly tone: Exclude<SettingsScopeTone, "local">;
  readonly onReturned: () => void;
}) {
  const webT = useWebT();
  const { scope } = ctx;
  const target = settingsScopeReturnTarget(ctx);
  const mixed = MIXED_PAGES.has(ctx.pathname) || MIXED_PAGES.has(ctx.pathname + "#" + (ctx.tab ?? ""));
  const Glyph = tone === "all" ? SettingsFleetSvg : SettingsMachinesSvg;
  return (
    <div data-settings-scope-bar={tone}>
      <span style={{ color: INK, display: "inline-flex", flexShrink: 0 }}>
        <Glyph size={16} />
      </span>
      <div role="status" data-settings-scope-bar-text="" style={text(13, INK, 500)}>
        {scope.kind === "environment" ? (
          <>
            <NamedMachine sentence={webT("settings.scope.editingRemote")} machine={scope.label} />
            {scope.online ? null : (
              <span data-settings-scope-bar-state="" style={text(13, MUTED)}>
                {webT(scope.machine?.state === "switched_off" ? "settings.scope.switchedOff" : "settings.scope.offline")}
              </span>
            )}
            {mixed ? (
              <span data-settings-scope-bar-note="" style={text(12, MUTED)}>
                {webT("settings.scope.appPreferencesLocal")}
              </span>
            ) : null}
          </>
        ) : scope.kind === "all" ? (
          <>
            <span>{scope.label}</span>
            <span data-settings-scope-bar-state="" style={text(13, MUTED)}>
              {webT("settings.scope.onlineCount", {
                online: String(scope.onlineMachines.length),
                total: String(scope.machines.length),
              })}
            </span>
          </>
        ) : scope.kind === "unavailable" ? (
          <>
            <span>{scope.label}</span>
            <span style={text(13, MUTED)}>{scope.message}</span>
          </>
        ) : null}
      </div>
      {target ? (
        <button
          type="button"
          data-settings-scope-return=""
          onClick={() => {
            ctx.selectMachine(target.nodeId);
            onReturned();
          }}
          style={text(13, INK, 500)}
        >
          {target.name
            ? webT("settings.scope.returnToLocal", { machine: target.name })
            : webT("settings.scope.returnToThisMachine")}
        </button>
      ) : null}
    </div>
  );
}

/** The sentence with the machine's name in a heavier weight, wherever the language puts it. */
function NamedMachine({ sentence, machine }: { readonly sentence: string; readonly machine: string }) {
  const at = sentence.indexOf("{machine}");
  if (at < 0) return <span>{sentence}</span>;
  return (
    <span>
      {sentence.slice(0, at)}
      <strong style={{ fontWeight: 600 }}>{machine}</strong>
      {sentence.slice(at + "{machine}".length)}
    </span>
  );
}
