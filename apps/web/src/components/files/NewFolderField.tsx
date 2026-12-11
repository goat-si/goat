// The inline name field of New folder (Files tree and Add project): Enter creates, Esc or leaving it empty cancels, a
// refusal stays under the field so the name can be corrected. Typing in an IME never submits mid-composition.
import { useId, useRef, useState } from "react";
import { useWebT } from "../../i18n/index";
import { isImeComposingEvent } from "../../ui-state/ime";
import { newFolderNameProblem } from "../../files/newFolderErrors";

export function NewFolderField(props: {
  /** Where the folder goes, as the person reads it (a folder path or the project's name). */
  readonly location: string;
  /** `a/b` makes nested folders (the Files tree); otherwise one name. */
  readonly nested: boolean;
  readonly initialName?: string;
  /** Resolves with an error to show, or null once the folder exists. */
  readonly onSubmit: (name: string) => Promise<string | null>;
  readonly onCancel: () => void;
}) {
  const t = useWebT();
  const id = useId();
  const [value, setValue] = useState(props.initialName ?? "");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const submit = async () => {
    const name = value.trim();
    if (!name) {
      props.onCancel();
      return;
    }
    const problem = newFolderNameProblem(name, props.nested);
    if (problem) {
      setError(problem);
      return;
    }
    setBusy(true);
    const failed = await props.onSubmit(name);
    setBusy(false);
    if (failed !== null) {
      setError(failed);
      inputRef.current?.focus();
    }
  };
  return (
    <div data-new-folder-field className="flex flex-col gap-1 px-2 py-1.5">
      <label htmlFor={id} className="truncate text-muted-foreground text-xs">
        {t("files.newFolder.in", { location: props.location })}
      </label>
      <input
        ref={inputRef}
        id={id}
        // oxlint-disable-next-line jsx-a11y/no-autofocus -- the field opens on an explicit New folder action
        autoFocus
        value={value}
        disabled={busy}
        spellCheck={false}
        autoComplete="off"
        placeholder={t("files.newFolder.placeholder")}
        aria-invalid={error !== null}
        aria-describedby={error !== null ? id + "-error" : id + "-hint"}
        onChange={(event) => {
          setValue(event.target.value);
          setError(null);
        }}
        onKeyDown={(event) => {
          if (isImeComposingEvent(event)) return;
          if (event.key === "Enter") {
            event.preventDefault();
            void submit();
          } else if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            props.onCancel();
          }
        }}
        onBlur={() => {
          if (!busy && value.trim() === "") props.onCancel();
        }}
        className="h-7 min-w-0 rounded-md border border-input bg-background px-2 text-foreground text-sm outline-none focus-visible:border-ring aria-invalid:border-destructive"
      />
      {error !== null ? (
        <p id={id + "-error"} role="alert" className="text-destructive text-xs">
          {error}
        </p>
      ) : (
        <p id={id + "-hint"} className="text-muted-foreground text-xs">
          {t("files.newFolder.hint")}
        </p>
      )}
    </div>
  );
}
