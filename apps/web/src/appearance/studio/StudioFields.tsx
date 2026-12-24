// Small controls the studio's tabs share: a labelled choice, a color with its hex value, and the code editor.
import { useId, useImperativeHandle, useRef, useState, type KeyboardEvent, type ReactNode, type Ref } from "react";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../../components/ui/select";
import { Input } from "../../components/ui/input";
import { useWebT } from "../../i18n/index.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { isSafeCssColor, parseColorToRgba } from "../../appearanceThemeImport.ts";
import { toHexColor } from "../../appearancePaletteTokens.ts";
import { indentLines, offsetAt, positionAt } from "./studioModel.ts";

export function StudioSection(props: { readonly title: string; readonly children: ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className="flex flex-col gap-1">
      <h3 id={id} className="m-0 text-xs font-medium text-muted-foreground">
        {props.title}
      </h3>
      {props.children}
    </section>
  );
}

export function StudioChoice<T extends string>(props: {
  readonly label: string;
  readonly value: T;
  readonly options: ReadonlyArray<{ readonly value: T; readonly label: string }>;
  readonly onChange: (value: T) => void;
  /** The label is only read aloud: the row already shows it. */
  readonly quiet?: boolean;
  readonly className?: string;
}) {
  const current = props.options.find((option) => option.value === props.value);
  const select = (
    <Select value={props.value} onValueChange={(value) => value !== null && props.onChange(value as T)}>
      <SelectTrigger size="sm" aria-label={props.label} className={props.className ?? "w-40"}>
        <SelectValue>{current?.label ?? props.value}</SelectValue>
      </SelectTrigger>
      <SelectPopup align="end" alignItemWithTrigger={false}>
        {props.options.map((option) => (
          <SelectItem key={option.value} hideIndicator value={option.value}>
            {option.label}
          </SelectItem>
        ))}
      </SelectPopup>
    </Select>
  );
  if (props.quiet) return select;
  return (
    <div className="flex min-h-8 items-center justify-between gap-3 text-sm">
      <span>{props.label}</span>
      {select}
    </div>
  );
}

export function StudioColor(props: {
  readonly id?: string;
  readonly label: string;
  /** Null shows `fallback` as a color the theme does not set. */
  readonly value: string | null;
  readonly fallback: string;
  readonly onChange: (value: string) => void;
  readonly onClear?: () => void;
}) {
  const webT = useWebT();
  const shown = props.value ?? props.fallback;
  const [typed, setTyped] = useState<string | null>(null);
  const color = parseColorToRgba(shown);
  const commit = () => {
    if (typed !== null && isSafeCssColor(typed)) props.onChange(typed.trim());
    setTyped(null);
  };
  return (
    <div className="flex min-h-8 items-center gap-2 text-sm" data-studio-color={props.id}>
      <input
        id={props.id ? `studio-color-${props.id}` : undefined}
        type="color"
        aria-label={props.label}
        value={color ? toHexColor(color) : "#000000"}
        onChange={(event) => props.onChange(event.currentTarget.value)}
        className="theme-studio-swatch"
      />
      <span className="min-w-0 flex-1 truncate">{props.label}</span>
      {props.onClear && props.value !== null ? (
        <button type="button" onClick={props.onClear} className="theme-studio-quiet">
          {webT("themeStudio.color.clear")}
        </button>
      ) : null}
      <Input
        size="sm"
        className="w-28 font-mono"
        spellCheck={false}
        aria-label={webT("themeStudio.color.value", { name: props.label })}
        aria-invalid={(typed !== null && !isSafeCssColor(typed)) || undefined}
        value={typed ?? shown}
        onChange={(event) => setTyped(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !isImeComposingEvent(event)) commit();
        }}
      />
    </div>
  );
}

export interface CodeEditorHandle {
  /** Puts the caret at a line and column, counted from 1. */
  goTo(line: number, column: number): void;
  /** Adds text at the end and puts the caret `caret` characters into it. */
  append(text: string, caret: number): void;
}

/** Changes the text the way typing does, so the browser's own undo takes it back. */
function replaceText(area: HTMLTextAreaElement, from: number, to: number, insert: string): void {
  area.focus();
  area.setSelectionRange(from, to);
  // execCommand is the one way to edit a text area and keep its undo history.
  if (!document.execCommand(insert ? "insertText" : "delete", false, insert)) {
    area.setRangeText(insert, from, to, "end");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  }
}

export function CodeEditor({ ref, ...props }: {
  readonly label: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly limitBytes: number;
  readonly invalid: boolean;
  readonly describedBy?: string;
  readonly ref?: Ref<CodeEditorHandle>;
}) {
  const webT = useWebT();
  const area = useRef<HTMLTextAreaElement>(null);
  const [caret, setCaret] = useState(0);
  // After Escape the next Tab leaves the editor, so the keyboard is never held in it.
  const [leaving, setLeaving] = useState(false);
  const { line, column } = positionAt(props.value, Math.min(caret, props.value.length));
  const used = new TextEncoder().encode(props.value).length;

  useImperativeHandle(ref, () => ({
    goTo(toLine, toColumn) {
      const at = offsetAt(props.value, toLine, toColumn);
      area.current?.focus();
      area.current?.setSelectionRange(at, at);
      setCaret(at);
    },
    append(text, within) {
      const node = area.current;
      if (!node) return;
      const end = node.value.length;
      replaceText(node, end, end, text);
      node.setSelectionRange(end + within, end + within);
      setCaret(end + within);
    },
  }));

  const keyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape") {
      event.stopPropagation();
      setLeaving(true);
      return;
    }
    if (event.key !== "Tab" || leaving || event.ctrlKey || event.metaKey || event.altKey) return;
    event.preventDefault();
    const node = event.currentTarget;
    const edit = indentLines(node.value, node.selectionStart, node.selectionEnd, event.shiftKey);
    if (node.value.slice(edit.from, edit.to) !== edit.insert) replaceText(node, edit.from, edit.to, edit.insert);
    node.setSelectionRange(edit.start, edit.end);
    setCaret(edit.end);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-1">
      <textarea
        ref={area}
        aria-label={props.label}
        aria-invalid={props.invalid || undefined}
        aria-describedby={props.describedBy}
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        wrap="off"
        value={props.value}
        onChange={(event) => {
          props.onChange(event.target.value);
          setCaret(event.target.selectionStart);
          setLeaving(false);
        }}
        onSelect={(event) => setCaret(event.currentTarget.selectionEnd)}
        onKeyDown={keyDown}
        onBlur={() => setLeaving(false)}
        className="theme-studio-code"
      />
      <div className="flex justify-between text-xs tabular-nums text-muted-foreground">
        <span data-studio-position="">{webT("themeStudio.code.position", { line, column })}</span>
        <span>{webT("themeStudio.code.size", { used: Math.ceil(used / 1000), limit: props.limitBytes / 1000 })}</span>
      </div>
    </div>
  );
}
