import { ROOM_MESSAGE_LIMIT, type RoomProvider } from "@goat/contracts";
import { useGT } from "gt-react";
import { useId, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { Textarea } from "../ui/textarea";

export function RoomProviderInput({
  placeholder,
  value,
  disabled,
  providers,
  mentionsEnabled = true,
  address,
  onChange,
}: {
  placeholder?: string | undefined;
  value: string;
  disabled: boolean;
  providers: readonly RoomProvider[];
  mentionsEnabled?: boolean;
  address: (handle: string) => string;
  onChange: (value: string) => void;
}) {
  const gt = useGT();
  const ref = useRef<HTMLTextAreaElement>(null);
  const listId = useId();
  const [caret, setCaret] = useState(0);
  const [index, setIndex] = useState(0);
  const [dismissed, setDismissed] = useState(false);
  const token = mentionsEnabled
    ? /(?:^|[^a-zA-Z0-9_.@+-])@([\p{L}\p{N}_ -]*)$/u.exec(value.slice(0, caret))?.[1]
    : undefined;
  const query = token?.toLowerCase();
  const candidates =
    !disabled && !dismissed && query !== undefined
      ? providers.filter((p) => [p.label, p.handle].some((s) => s.toLowerCase().includes(query)))
      : [];
  const active = Math.min(index, candidates.length - 1);
  const highlighted = candidates[active];
  function insert(provider: RoomProvider) {
    if (token === undefined) return;
    const start = caret - token.length;
    const existing = value.slice(start);
    // Replace the rest of a known mention when editing inside it. Ordinary text
    // after the caret belongs to the instruction, even if it starts with a word.
    const previous = providers
      .flatMap((p) => [address(p.handle), p.handle])
      .filter(
        (name) =>
          name.length >= token.length &&
          existing.toLowerCase().startsWith(name.toLowerCase()) &&
          !/^[a-zA-Z0-9_-]/u.test(existing.slice(name.length)),
      )
      .sort((a, b) => b.length - a.length)[0];
    const suffix = value.slice(previous ? start + previous.length : caret).replace(/^ /u, "");
    const prefix = value.slice(0, start) + address(provider.handle) + " ";
    const next = prefix + suffix;
    if (next.length > ROOM_MESSAGE_LIMIT) return;
    flushSync(() => {
      onChange(next);
      setDismissed(true);
    });
    ref.current?.focus();
    ref.current?.setSelectionRange(prefix.length, prefix.length);
  }
  return (
    <>
      <Textarea
        unstyled
        size="sm"
        className="block w-full [&_textarea]:resize-none"
        ref={ref}
        aria-label={gt("Room message")}
        value={value}
        disabled={disabled}
        placeholder={placeholder ?? gt("Type @ to mention a provider and tell it what to do")}
        aria-controls={candidates.length ? listId : undefined}
        aria-activedescendant={highlighted ? listId + highlighted.handle : undefined}
        maxLength={ROOM_MESSAGE_LIMIT}
        onBlur={() => setDismissed(true)}
        onSelect={(e) => {
          setCaret(e.currentTarget.selectionStart);
        }}
        onChange={(e) => {
          onChange(e.target.value);
          setCaret(e.target.selectionStart);
          setIndex(0);
          setDismissed(false);
        }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing || e.keyCode === 229) return;
          if (!highlighted) {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              e.currentTarget.form?.requestSubmit();
            }
            return;
          }
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            const next =
              (active + (e.key === "ArrowDown" ? 1 : -1) + candidates.length) % candidates.length;
            const candidate = candidates[next];
            if (!candidate) return;
            setIndex(next);
            document
              .getElementById(listId + candidate.handle)
              ?.scrollIntoView({ block: "nearest" });
          } else if (e.key === "Enter" && !e.shiftKey) {
            e.preventDefault();
            insert(highlighted);
          } else if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            setDismissed(true);
          }
        }}
      />
      {token !== undefined && !providers.length && (
        <p className="text-sm text-muted-foreground">{gt("No providers available")}</p>
      )}
      {candidates.length > 0 && (
        <div
          id={listId}
          role="listbox"
          aria-label={gt("Providers")}
          className="dropdown-glass absolute bottom-full left-0 z-40 mb-2 max-h-[min(12rem,40dvh)] w-64 max-w-full overflow-y-auto overscroll-contain rounded-lg border border-border p-1 text-popover-foreground shadow-lg"
        >
          {candidates.map((p, i) => (
            <button
              type="button"
              role="option"
              aria-selected={i === active}
              id={listId + p.handle}
              key={p.handle}
              tabIndex={-1}
              onMouseDown={(e) => e.preventDefault()}
              onPointerMove={() => setIndex(i)}
              onClick={() => insert(p)}
              className="flex w-full items-baseline justify-between gap-2 rounded px-2 py-1 text-left text-sm aria-selected:bg-accent"
            >
              <span className="min-w-0 truncate">{p.label}</span>
              {address(p.handle) !== p.label && (
                <span className="min-w-0 truncate text-xs text-muted-foreground">
                  @{address(p.handle)}
                </span>
              )}
            </button>
          ))}
        </div>
      )}
    </>
  );
}
