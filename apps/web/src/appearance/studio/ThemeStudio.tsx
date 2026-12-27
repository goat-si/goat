// The Theme Studio: one panel that restyles the app behind it. A change shows at once in this window only. Saving asks for
// Keep within 15 seconds, and only then writes to the host.
import "./studio.css";
import { lazy, Suspense, useId, useRef, useState, type ChangeEvent, type KeyboardEvent } from "react";
import { flushSync } from "react-dom";
import { THEME_CSS_HOOKS, type ThemeCssHook } from "@goat2/shared/themeCssHooks";
import { MARK_RANKS, MARK_TONES } from "../../lib/markdown/inlineMarks.ts";
import type { ThemeAppearance } from "@goat2/client/theme-palettes";
import { MousePointerClickIcon, XIcon } from "~/components/solar";
import { getAppearancePaletteState, setThemePreview, subscribeAppearancePalette, useAppearancePaletteState } from "../../appearanceHostSync.ts";
import { recordToImportedTheme } from "../../appearanceHostRecords.ts";
import type { ImportedThemePalette } from "../../appearanceThemeImport.ts";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import { useTheme } from "../../hooks/useTheme.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { THEME_CSS_MAX_LENGTH } from "../../lib/themeCssSanitizer.ts";
import { importThemeJson, modeToShowTheme } from "../../themeFileImport.ts";
import { MARK_INTENSITIES, MARK_SHAPES, readMarkStyle, startMarkTheme, STOCK_MARK_TONES, type MarkStyle } from "../markTheme.ts";
import { DEFAULT_BACKGROUND_OPACITY } from "../themeBackground.ts";
import { BACKGROUND_MAX_BYTES, BACKGROUND_TYPES, convertVsCodeTheme } from "../themeStudioApi.ts";
import { startInspector } from "./inspector.ts";
import { CodeEditor, StudioChoice, StudioColor, StudioSection, type CodeEditorHandle } from "./StudioFields.tsx";
import { StudioRows } from "./StudioRows.tsx";
import {
  COLOR_AREAS,
  colorsOf,
  draftProblem,
  saveStudioTheme,
  startingTheme,
  studioRole,
  themeToJson,
  withColor,
  type ColorArea,
  type PendingImage,
  type SaveResult,
  type StudioProblem,
} from "./studioModel.ts";
import { startTrial } from "./trialBar.tsx";
import { localizeFixedMessage } from "../../settings/fixedMessages.ts";

const ThemeSearchSection = lazy(() => import("../../components/settings/ThemeSearchSection").then((m) => ({ default: m.ThemeSearchSection })));

const TABS = ["colors", "marks", "css", "json", "image", "rows"] as const;
type Tab = (typeof TABS)[number];
const JSON_MAX_BYTES = 256_000;

interface Draft {
  readonly theme: ImportedThemePalette;
  readonly image: PendingImage;
  readonly dirty: boolean;
  /** Counts starts, so an editor with text of its own begins again too. */
  readonly start: number;
}

// An unsaved draft waits here while the panel is closed. A reload forgets it, like the preview.
let keptDraft: Draft | null = null;
let starts = 0;
const nextStart = () => ++starts;

/** What runs beside the open panel, each with the function that ends it. */
const open: { stopTrial: (() => void) | null; stopInspector: (() => void) | null } = { stopTrial: null, stopInspector: null };
function endTrial(): void {
  const stop = open.stopTrial;
  open.stopTrial = null;
  stop?.();
}
function endInspector(): void {
  const stop = open.stopInspector;
  open.stopInspector = null;
  stop?.();
}

/** Shows a draft, unless it cannot be shown or an agent's theme is asking its own question. */
function preview(draft: Draft | null): void {
  if (draft && draftProblem(draft.theme)) return;
  setThemePreview(draft?.dirty && !getAppearancePaletteState().themeReview ? draft.theme : null);
}

/** The panel's ref: shows a kept draft again when it opens, and leaves nothing running or previewed when it closes. */
function openPanel(panel: HTMLElement | null) {
  startMarkTheme();
  preview(keptDraft);
  // The person has to see the agent's theme they are asked to keep, so the studio's question and draft give way.
  const stopWatching = subscribeAppearancePalette(() => {
    if (!getAppearancePaletteState().themeReview) return;
    endTrial();
    setThemePreview(null);
  });
  panel?.focus();
  return () => {
    stopWatching();
    endInspector();
    endTrial();
    setThemePreview(null);
  };
}

type T = ReturnType<typeof useWebT>;

function problemText(problem: StudioProblem, webT: T): string {
  if (problem.kind === "name") return webT("themeStudio.problem.name");
  if (problem.kind === "contrast") {
    return webT(problem.mode === "dark" ? "themeStudio.problem.contrastDark" : "themeStudio.problem.contrastLight", { ratio: problem.ratio.toFixed(1) });
  }
  return webT(`themeStudio.css.problem.${problem.problem.code}` as WebTranslationKey, { part: problem.problem.detail });
}

export function ThemeStudio({ onClose }: { readonly onClose: () => void }) {
  const webT = useWebT();
  const { resolvedTheme, setAppearanceMode } = useTheme();
  const { themeReview, preview: previewed } = useAppearancePaletteState();
  const fresh = (): Draft => ({
    theme: startingTheme(getAppearancePaletteState(), (name) => webT("themeStudio.copyName", { name }), webT("settings.appearance.palette.default")),
    image: undefined,
    dirty: false,
    start: nextStart(),
  });
  const [draft, setDraft] = useState<Draft>(() => keptDraft ?? fresh());
  const [tab, setTab] = useState<Tab>("colors");
  const goTo = (next: Tab) => {
    setTab(next);
    // The JSON tab starts again from the draft each time it opens.
    setJsonBroken(false);
  };
  const [inspecting, setInspecting] = useState(false);
  const [picked, setPicked] = useState<ThemeCssHook | null>(null);
  const [trial, setTrial] = useState(false);
  const [result, setResult] = useState<SaveResult | null>(null);
  const [saving, setSaving] = useState(false);
  const [jsonBroken, setJsonBroken] = useState(false);
  const cssEditor = useRef<CodeEditorHandle>(null);
  const id = useId();
  const panelId = `${id}-studio`;
  const problem = draftProblem(draft.theme);

  const show = (next: Draft) => {
    const before = draft.image?.url;
    if (before && before !== next.image?.url) URL.revokeObjectURL(before);
    keptDraft = next.dirty ? next : null;
    setDraft(next);
    preview(next);
  };
  const edit = (theme: ImportedThemePalette, ...chosen: [image?: PendingImage]) => {
    const image = chosen.length > 0 ? chosen[0] : draft.image;
    setResult(null);
    // The question on screen was about the theme before this change.
    endTrial();
    show({ ...draft, theme, image, dirty: true });
  };

  const point = () => {
    if (inspecting) return endInspector();
    setInspecting(true);
    const stop = startInspector({
      onStop: endInspector,
      onPick: ({ hook }) => {
        endInspector();
        setPicked(hook);
        // The tab is drawn before its color field takes the focus.
        flushSync(() => goTo(hook.role ? "colors" : hook.selector.startsWith("[data-mark") ? "marks" : "css"));
        if (hook.role) document.getElementById(`studio-color-${studioRole(hook.role)}`)?.focus();
      },
    });
    open.stopInspector = () => {
      stop();
      setInspecting(false);
    };
  };
  const writeRule = (selector: string) => {
    flushSync(() => {
      goTo("css");
      setPicked(null);
    });
    const rule = `${draft.theme.css?.trim() ? "\n\n" : ""}${selector} {\n  `;
    cssEditor.current?.append(`${rule}\n}`, rule.length);
  };

  const save = () => {
    const kept = draft;
    setResult(null);
    endInspector();
    const stopBar = startTrial({
      name: kept.theme.label,
      onFocusLost: () => document.getElementById(panelId)?.focus(),
      onUndo: () => {
        endTrial();
        setThemePreview(null);
      },
      onKeep: () => {
        endTrial();
        setSaving(true);
        void saveStudioTheme(kept.theme, kept.image).then((answer) => {
          // The panel closed while this saved: a saved draft is done, and nothing stays previewed.
          if (!document.getElementById(panelId)) {
            if (answer.ok) keptDraft = null;
            return;
          }
          setSaving(false);
          setResult(answer);
          if (!answer.ok) return preview(kept);
          show(fresh());
        });
      },
    });
    open.stopTrial = () => {
      stopBar();
      setTrial(false);
    };
    preview(kept);
    setTrial(true);
  };

  // A theme with colors for one mode only shows in that mode. Nobody can keep a look they have not seen.
  const otherMode = modeToShowTheme(draft.theme, resolvedTheme);
  const status = problem
    ? problemText(problem, webT)
    : themeReview
      ? webT("themeStudio.status.review")
      : result
        ? result.ok
          ? webT(result.device ? "themeStudio.status.device" : "themeStudio.status.saved")
          : result.reason
            ? webT("themeStudio.status.failed", { reason: result.reason })
            : webT("themeStudio.status.refused")
        : webT(!draft.dirty ? "themeStudio.status.clean" : !previewed ? "themeStudio.status.undone" : otherMode ? `themeStudio.status.${otherMode}Only` : "themeStudio.status.live");
  const unreadJson = tab === "json" && jsonBroken;
  const alarming = problem !== null || result?.ok === false;

  const tabKey = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (step === 0) return;
    event.preventDefault();
    const next = TABS[(TABS.indexOf(tab) + step + TABS.length) % TABS.length] ?? tab;
    goTo(next);
    document.getElementById(`${id}-tab-${next}`)?.focus();
  };

  return (
    <div ref={openPanel} id={panelId} data-theme-studio-panel="" role="dialog" aria-modal={false} aria-labelledby={`${id}-title`} tabIndex={-1} className="theme-studio-panel">
      <header className="flex items-center gap-2 px-3 pt-3">
        <h2 id={`${id}-title`} className="m-0 flex-1 text-sm font-semibold">
          {webT("themeStudio.title")}
        </h2>
        <Button type="button" variant="ghost" size="compact" aria-pressed={inspecting} data-studio-inspect="" onClick={point}>
          <MousePointerClickIcon />
          {webT(inspecting ? "themeStudio.inspect.stop" : "themeStudio.inspect.start")}
        </Button>
        <Button type="button" variant="ghost" size="icon-xs" aria-label={webT("themeStudio.close")} onClick={onClose}>
          <XIcon />
        </Button>
      </header>

      <div role="tablist" aria-label={webT("themeStudio.title")} className="theme-studio-tabs goat2-segmented" data-size="lg" data-fill="auto" onKeyDown={tabKey}>
        {TABS.map((name) => (
          <button
            key={name}
            id={`${id}-tab-${name}`}
            type="button"
            role="tab"
            aria-selected={tab === name}
            aria-controls={`${id}-panel`}
            tabIndex={tab === name ? 0 : -1}
            data-studio-tab={name}
            className="goat2-segment"
            onClick={() => goTo(name)}
          >
            {webT(`themeStudio.tab.${name}` as WebTranslationKey)}
          </button>
        ))}
      </div>

      <div id={`${id}-panel`} inert={saving} role="tabpanel" aria-labelledby={`${id}-tab-${tab}`} className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-3">
        {inspecting ? <p className="theme-studio-hint" role="status">{webT("themeStudio.inspect.hint")}</p> : null}
        {picked && !inspecting ? (
          <div className="flex items-center gap-2 text-xs" data-studio-picked={picked.selector}>
            <code className="min-w-0 flex-1 truncate">{picked.selector}</code>
            <button
              type="button"
              className="theme-studio-quiet"
              onClick={() => writeRule(picked.selector)}
            >
              {webT("themeStudio.inspect.writeCss")}
            </button>
          </div>
        ) : null}
        {tab === "colors" ? <Colors theme={draft.theme} mode={resolvedTheme} webT={webT} onChange={edit} /> : null}
        {tab === "marks" ? <Marks theme={draft.theme} mode={resolvedTheme} webT={webT} onChange={edit} /> : null}
        {tab === "css" ? (
          <>
            <p id={`${id}-css-hint`} className="theme-studio-hint">{webT("themeStudio.css.hint")}</p>
            <StudioChoice
              label={webT("themeStudio.css.insert")}
              className="w-56"
              value=""
              options={[{ value: "", label: webT("themeStudio.css.choosePart") }, ...THEME_CSS_HOOKS.map((hook) => ({ value: hook.selector, label: hook.selector }))]}
              onChange={(selector) => selector && writeRule(selector)}
            />
            <CodeEditor
              ref={cssEditor}
              label={webT("themeStudio.css.label")}
              describedBy={`${id}-css-hint ${id}-status`}
              value={draft.theme.css ?? ""}
              limitBytes={THEME_CSS_MAX_LENGTH}
              invalid={problem?.kind === "css"}
              onChange={(css) => {
                const { css: _css, ...rest } = draft.theme;
                edit(css.trim() ? { ...rest, css } : rest);
              }}
            />
            {problem?.kind === "css" ? (
              <button type="button" className="theme-studio-quiet self-start" data-studio-goto="" onClick={() => cssEditor.current?.goTo(problem.problem.line, problem.problem.column)}>
                {webT("themeStudio.css.goTo", { line: problem.problem.line })}
              </button>
            ) : null}
          </>
        ) : null}
        {tab === "json" ? (
          <JsonTab
            key={draft.start}
            theme={draft.theme}
            webT={webT}
            dirty={draft.dirty}
            onBroken={setJsonBroken}
            onChange={edit}
            onInstalled={(theme) => {
              show(fresh());
              const mode = modeToShowTheme(theme, resolvedTheme);
              if (mode) setAppearanceMode(mode);
            }}
          />
        ) : null}
        {tab === "image" ? <ImageTab theme={draft.theme} webT={webT} onChange={edit} /> : null}
        {tab === "rows" ? <StudioRows /> : null}
      </div>

      <footer className="theme-studio-footer">
        <p id={`${id}-status`} role={alarming ? "alert" : "status"} data-studio-status="" className={alarming ? "m-0 text-xs text-destructive" : "theme-studio-hint"}>
          {status}
        </p>
        <div className="flex items-center gap-2">
          <Input size="sm" className="min-w-0 flex-1" aria-label={webT("themeStudio.name")} maxLength={80} disabled={saving} value={draft.theme.label} onChange={(event) => edit({ ...draft.theme, label: event.target.value })} />
          <Button type="button" variant="ghost" size="compact" disabled={!draft.dirty || trial || saving} onClick={() => {
              setJsonBroken(false);
              show(fresh());
            }}>
            {webT("themeStudio.discard")}
          </Button>
          <Button type="button" size="compact" data-studio-save="" disabled={!draft.dirty || problem !== null || unreadJson || otherMode !== null || themeReview !== null || trial || saving} onClick={save}>
            {webT("themeStudio.save")}
          </Button>
        </div>
      </footer>
    </div>
  );
}

interface TabProps {
  readonly theme: ImportedThemePalette;
  readonly webT: T;
  readonly onChange: (theme: ImportedThemePalette, image?: PendingImage) => void;
}

function Colors({ theme, mode, webT, onChange }: TabProps & { readonly mode: ThemeAppearance }) {
  const colors = colorsOf(theme, mode);
  return (
    <>
      <p className="theme-studio-hint">{webT(mode === "dark" ? "themeStudio.colors.dark" : "themeStudio.colors.light")}</p>
      {(Object.keys(COLOR_AREAS) as ColorArea[]).map((area) => (
        <StudioSection key={area} title={webT(`themeStudio.area.${area}` as WebTranslationKey)}>
          {COLOR_AREAS[area].map((role) => (
            <StudioColor
              key={role}
              id={role}
              label={webT(`themeStudio.role.${role}` as WebTranslationKey)}
              value={colors[role] ?? null}
              fallback={colors["canvas"] ?? ""}
              onChange={(value) => onChange(withColor(theme, mode, role, value))}
            />
          ))}
        </StudioSection>
      ))}
    </>
  );
}

function Marks({ theme, mode, webT, onChange }: TabProps & { readonly mode: ThemeAppearance }) {
  const style = readMarkStyle(theme.marks);
  const change = (next: Partial<MarkStyle>) => {
    const base = style ?? { shape: "highlighter", intensity: "medium", ranks: {}, tones: {} };
    onChange({ ...theme, marks: { ...base, ...next } });
  };
  const without = (map: Readonly<Record<string, string>>, key: string) => Object.fromEntries(Object.entries(map).filter(([name]) => name !== key));
  const stock = STOCK_MARK_TONES[mode];
  return (
    <>
      <p className="theme-studio-hint">{webT("themeStudio.marks.hint")}</p>
      <div className="chat-markdown rounded-lg bg-background p-3 text-sm">
        <p data-has-mark-rank="1" className="m-0">
          <mark data-mark-rank="1" data-mark-tone="neutral">{webT("themeStudio.marks.rank1")}</mark>
          {", "}
          <mark data-mark-rank="2" data-mark-tone="neutral">{webT("themeStudio.marks.rank2")}</mark>
          {", "}
          <mark data-mark-rank="3" data-mark-tone="neutral">{webT("themeStudio.marks.rank3")}</mark>
          {", "}
          <mark data-mark-rank="1" data-mark-tone="good">{webT("themeStudio.marks.good")}</mark>
          {", "}
          <mark data-mark-rank="1" data-mark-tone="danger">{webT("themeStudio.marks.danger")}</mark>
        </p>
      </div>
      <div>
        <StudioChoice
          label={webT("themeStudio.marks.intensity")}
          value={style?.intensity ?? "off"}
          options={MARK_INTENSITIES.map((value) => ({ value, label: webT(`themeStudio.marks.intensity.${value}` as WebTranslationKey) }))}
          onChange={(intensity) => change({ intensity })}
        />
        <StudioChoice
          label={webT("themeStudio.marks.shape")}
          value={style?.shape ?? "highlighter"}
          options={MARK_SHAPES.map((value) => ({ value, label: webT(`themeStudio.marks.shape.${value}` as WebTranslationKey) }))}
          onChange={(shape) => change({ shape })}
        />
      </div>
      <StudioSection title={webT("themeStudio.marks.ranks")}>
        {MARK_RANKS.map((rank) => (
          <StudioColor
            key={rank}
            label={webT(`themeStudio.marks.rank${rank}` as WebTranslationKey)}
            value={style?.ranks[rank] ?? null}
            fallback={style?.tones["neutral"] ?? stock.neutral}
            onChange={(value) => change({ ranks: { ...style?.ranks, [rank]: value } })}
            onClear={() => change({ ranks: without(style?.ranks ?? {}, String(rank)) })}
          />
        ))}
      </StudioSection>
      <StudioSection title={webT("themeStudio.marks.tones")}>
        {MARK_TONES.map((tone) => (
          <StudioColor
            key={tone}
            label={webT(`themeStudio.marks.${tone}` as WebTranslationKey)}
            value={style?.tones[tone] ?? null}
            fallback={stock[tone]}
            onChange={(value) => change({ tones: { ...style?.tones, [tone]: value } })}
            onClear={() => change({ tones: without(style?.tones ?? {}, tone) })}
          />
        ))}
      </StudioSection>
    </>
  );
}

/** Open VSX search. Its requests stop when it closes. */
function OpenVsx({ onInstalled }: { readonly onInstalled: (theme: ImportedThemePalette | undefined) => void }) {
  const [requests] = useState(() => new AbortController());
  const [hold] = useState(() => () => () => requests.abort());
  return (
    <div ref={hold}>
      <Suspense fallback={null}>
        <ThemeSearchSection signal={requests.signal} onInstalled={([first]) => onInstalled(first)} />
      </Suspense>
    </div>
  );
}

/** A theme file of any kind GOAT reads. The host converts VS Code files when it can, and this window does otherwise. */
async function readThemeFile(text: string, name: string) {
  const local = await importThemeJson(text, name);
  if (!local.ok || !getAppearancePaletteState().studioSupported || !/"(?:tokenColors|editor\.background)"/.test(text)) return local;
  const theme = await convertVsCodeTheme(text, name.replace(/\.[^.]+$/, "")).then((record) => recordToImportedTheme(record, "native-json"), () => null);
  return theme ? { ok: true as const, theme } : local;
}

function JsonTab(props: { readonly theme: ImportedThemePalette; readonly webT: T; readonly dirty: boolean; readonly onBroken: (broken: boolean) => void; readonly onChange: (theme: ImportedThemePalette) => void; readonly onInstalled: (theme: ImportedThemePalette) => void }) {
  const { theme, webT } = props;
  const [text, setText] = useState(() => themeToJson(theme));
  const [error, setProblem] = useState<string | null>(null);
  const setError = (reason: string | null) => {
    setProblem(reason);
    props.onBroken(reason !== null);
  };
  const [searching, setSearching] = useState(false);
  const request = useRef(0);
  const file = useRef<HTMLInputElement>(null);
  const hint = useId();

  const apply = async (reading: ReturnType<typeof importThemeJson>, mine: number, imported: boolean) => {
    const answer = await reading;
    if (mine !== request.current) return;
    if (!answer.ok) return setError(localizeFixedMessage(answer.detail));
    setError(null);
    // The draft keeps its identity: this edits a theme, whatever the text calls itself.
    const { id: _id, ...read } = answer.theme;
    const next = { ...read, id: theme.id, ...(theme.backgroundImage ? { backgroundImage: theme.backgroundImage } : {}) };
    if (imported) setText(themeToJson(next));
    props.onChange(next);
  };
  const type = (value: string) => {
    setText(value);
    void apply(importThemeJson(value), ++request.current, false);
  };
  const open = (event: ChangeEvent<HTMLInputElement>) => {
    const chosen = event.target.files?.[0];
    event.target.value = "";
    if (chosen) void apply(chosen.text().then((content) => readThemeFile(content, chosen.name)), ++request.current, true);
  };

  return (
    <>
      <div className="flex flex-wrap gap-2">
        <input ref={file} type="file" accept=".json,.jsonc,application/json" className="sr-only" tabIndex={-1} aria-label={webT("themeStudio.json.open")} onChange={open} />
        <Button type="button" variant="outline" size="compact" onClick={() => file.current?.click()}>
          {webT("themeStudio.json.open")}
        </Button>
        <Button type="button" variant="outline" size="compact" aria-expanded={searching} disabled={props.dirty && !searching} aria-describedby={props.dirty ? hint : undefined} onClick={() => setSearching(!searching)}>
          {webT("themeStudio.json.openVsx")}
        </Button>
      </div>
      {props.dirty && !searching ? <p id={hint} className="theme-studio-hint">{webT("themeStudio.json.openVsxDirty")}</p> : null}
      {searching && !props.dirty ? (
        <OpenVsx
          onInstalled={(theme) => {
            setSearching(false);
            if (!theme) return;
            setText(themeToJson(theme));
            props.onInstalled(theme);
          }}
        />
      ) : null}
      <CodeEditor label={webT("themeStudio.json.label")} value={text} limitBytes={JSON_MAX_BYTES} invalid={error !== null} onChange={type} />
      {error ? (
        <p role="alert" className="m-0 text-xs text-destructive" data-studio-json-error="">
          {webT("themeStudio.json.problem", { reason: error })}
        </p>
      ) : null}
    </>
  );
}

function ImageTab({ theme, webT, onChange }: TabProps) {
  const [error, setError] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const image = theme.backgroundImage;
  const opacity = typeof image?.["opacity"] === "number" ? image["opacity"] : DEFAULT_BACKGROUND_OPACITY;
  const choose = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    if (!BACKGROUND_TYPES.includes(file.type)) return setError(webT("themeStudio.image.wrongType"));
    if (file.size > BACKGROUND_MAX_BYTES) return setError(webT("themeStudio.image.tooLarge"));
    setError(null);
    const url = URL.createObjectURL(file);
    onChange({ ...theme, backgroundImage: { fileName: file.name, mimeType: file.type, url, opacity } }, { file, url });
  };
  return (
    <>
      <p className="theme-studio-hint">{webT("themeStudio.image.hint")}</p>
      <div className="flex items-center gap-2">
        <input ref={input} type="file" accept={BACKGROUND_TYPES.join(",")} className="sr-only" tabIndex={-1} aria-label={webT("themeStudio.image.choose")} data-studio-image="" onChange={choose} />
        <Button type="button" variant="outline" size="compact" onClick={() => input.current?.click()}>
          {webT("themeStudio.image.choose")}
        </Button>
        {image ? (
          <Button
            type="button"
            variant="ghost"
            size="compact"
            onClick={() => {
              const { backgroundImage: _image, ...rest } = theme;
              onChange(rest, null);
            }}
          >
            {webT("themeStudio.image.remove")}
          </Button>
        ) : null}
        <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">{typeof image?.["fileName"] === "string" ? image["fileName"] : ""}</span>
      </div>
      {image ? (
        <label className="flex items-center gap-3 text-sm">
          <span>{webT("themeStudio.image.strength")}</span>
          <input
            type="range"
            min={5}
            max={100}
            step={5}
            value={Math.round(opacity * 100)}
            onChange={(event) => onChange({ ...theme, backgroundImage: { ...image, opacity: event.currentTarget.valueAsNumber / 100 } })}
            className="settings-slider min-w-0 flex-1"
            // The fill ends under the thumb, which travels from 5 to 100 and stops half its 1rem before each end.
            style={{ ["--settings-slider-progress" as string]: `calc((100% - 1rem) * ${(Math.round(opacity * 100) - 5) / 95})` }}
          />
          <output className="theme-studio-percent w-10 text-xs tabular-nums">{Math.round(opacity * 100)}%</output>
        </label>
      ) : null}
      {error ? <p role="alert" className="m-0 text-xs text-destructive">{error}</p> : null}
    </>
  );
}
