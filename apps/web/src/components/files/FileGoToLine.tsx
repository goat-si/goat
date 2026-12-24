import { useEffect, useRef, useState } from "react";

import { InputGroup, InputGroupInput } from "~/components/ui/input-group";
import { isImeComposingEvent } from "~/ui-state/ime";
import "../../i18n/groups/fileView.ts";
import { useWebT } from "../../i18n/index.ts";

function lineCountOf(contents: string): number {
  return contents.split(/\r\n|\r|\n/).length;
}

/** "42" or "42:7" (VS Code's line:column), within the file. */
function parseLine(value: string, lineCount: number): number | null {
  const match = /^\s*(\d+)(?::\d+)?\s*$/.exec(value);
  const line = match ? Number(match[1]) : Number.NaN;
  return Number.isInteger(line) && line >= 1 && line <= lineCount ? line : null;
}

export function FileGoToLine(props: {
  contents: string;
  shortcut: string | null;
  onSubmit: (line: number) => void;
  onClose: () => void;
}) {
  const t = useWebT();
  const lineCount = lineCountOf(props.contents);
  const [value, setValue] = useState("");
  const [invalid, setInvalid] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => inputRef.current?.focus(), []);
  return (
    <InputGroup variant="ghost" className="h-7 w-40 shrink-0">
      <InputGroupInput
        ref={inputRef}
        type="text"
        inputMode="numeric"
        size="sm"
        aria-label={t("fileView.goToLine.label")}
        aria-invalid={invalid || undefined}
        placeholder={
          props.shortcut
            ? t("fileView.goToLine.rangeShortcut", { count: lineCount, shortcut: props.shortcut })
            : t("fileView.goToLine.range", { count: lineCount })
        }
        value={value}
        onChange={(event) => {
          setValue(event.target.value);
          setInvalid(false);
        }}
        onKeyDown={(event) => {
          if (isImeComposingEvent(event)) return;
          if (event.key === "Escape") {
            event.preventDefault();
            props.onClose();
          } else if (event.key === "Enter") {
            event.preventDefault();
            const line = parseLine(value, lineCount);
            if (line === null) setInvalid(true);
            else props.onSubmit(line);
          }
        }}
        onBlur={props.onClose}
      />
    </InputGroup>
  );
}
