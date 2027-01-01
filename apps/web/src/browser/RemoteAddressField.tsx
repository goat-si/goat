// The address field of a remote browser's toolbar.
import type { RefObject } from "react";
import { GlobeIcon } from "../components/solar/index";
import { useWebT } from "../i18n/index";
import { cn } from "../lib/utils";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { SiteAddress } from "./SiteAddress.tsx";

export function RemoteAddressField({ machineName, displayedAddress, addressDraft, storedUrl, label, openNewTabNext, navigating, disabled, addressInputRef, onAddressDraftChange, onOpenNewTabNextChange }: {
  readonly machineName: string;
  readonly displayedAddress: string;
  readonly addressDraft: string | null;
  /** The address the person opened last. The host does not say where the page went from there. */
  readonly storedUrl: string | undefined;
  readonly label: string | undefined;
  readonly openNewTabNext: boolean;
  readonly navigating: boolean;
  readonly disabled: boolean;
  readonly addressInputRef: RefObject<HTMLInputElement | null>;
  readonly onAddressDraftChange: (value: string | null) => void;
  readonly onOpenNewTabNextChange: (next: boolean) => void;
}) {
  const t = useWebT();
  // An input always shows the start of its text, so a long host is drawn over it until the person edits it.
  const drawnAddress = storedUrl && displayedAddress === storedUrl ? storedUrl : null;
  return (
    <div className="relative flex min-w-0 flex-1 items-center">
      <GlobeIcon className="pointer-events-none absolute left-2 size-3.5 text-muted-foreground/70" />
      <input
        ref={addressInputRef}
        type="text"
        value={displayedAddress}
        disabled={disabled}
        aria-label={t("browser.remote.addressAria", { machine: machineName })}
        placeholder={t(navigating ? "browser.remote.opening" : "browser.remote.addressPlaceholder", { machine: machineName })}
        data-remote-browser-address-input=""
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        onFocus={(ev) => {
          if (addressDraft === null) {
            onAddressDraftChange(storedUrl ?? (label && !openNewTabNext ? label : ""));
          }
          ev.currentTarget.select();
        }}
        onChange={(ev) => onAddressDraftChange(ev.currentTarget.value)}
        onBlur={() => {
          if (addressDraft !== null && addressDraft.trim() === "") {
            onAddressDraftChange(null);
            onOpenNewTabNextChange(false);
          }
        }}
        onKeyDown={(ev) => {
          if (ev.key === "Escape" && !isImeComposingEvent(ev)) {
            onAddressDraftChange(null);
            onOpenNewTabNextChange(false);
            ev.currentTarget.blur();
          }
        }}
        className={cn(
          "peer h-7 w-full min-w-0 rounded-md border border-border/70 bg-muted/40 pl-7 pr-2 text-xs text-foreground placeholder:text-placeholder focus:border-ring focus:bg-background focus:outline-none disabled:cursor-not-allowed disabled:opacity-50",
          drawnAddress && "not-focus:text-transparent",
        )}
      />
      {drawnAddress ? (
        <span
          aria-hidden="true"
          data-remote-browser-address=""
          className="pointer-events-none absolute right-[calc(0.5rem+1px)] left-[calc(1.75rem+1px)] text-xs text-foreground peer-focus:hidden peer-disabled:opacity-50 forced-colors:hidden"
        >
          <SiteAddress address={drawnAddress} />
        </span>
      ) : null}
    </div>
  );
}
