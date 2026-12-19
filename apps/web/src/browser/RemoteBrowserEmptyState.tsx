// Status & quick-open empty state extracted from RemoteBrowserLiveView.tsx
// so every browser live-view module stays strictly <= 600 lines.
import { useWebT, type WebTranslationKey } from "../i18n/index";
import { Button } from "../components/ui/button";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import type { RemoteBrowserNoPictureState as NoPictureState } from "./remoteBrowserInput";

const MESSAGE: Record<NoPictureState, WebTranslationKey> = {
  "relay-off": "browser.remote.relayOff",
  offline: "browser.remote.offline",
  connecting: "browser.remote.connecting",
  unsupported: "browser.remote.unsupported",
  waiting: "browser.remote.waiting",
  closed: "browser.remote.closed",
  private: "browser.remote.private",
  paused: "browser.remote.paused",
  stopped: "browser.remote.stopped",
  "capture-failed": "browser.remote.captureFailed",
};

interface RemoteBrowserEmptyStateProps {
  readonly state: NoPictureState;
  readonly machineName: string;
  readonly showEmptyOpenForm: boolean;
  readonly navigating: boolean;
  readonly addressDraft: string | null;
  readonly onNavigateSubmit: (rawValue: string) => void;
}

export function RemoteBrowserEmptyState({
  state,
  machineName,
  showEmptyOpenForm,
  navigating,
  addressDraft,
  onNavigateSubmit,
}: RemoteBrowserEmptyStateProps) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();

  return (
    <div className="flex max-w-md flex-col items-center gap-3 px-6 text-center">
      <p role="status" className="text-sm leading-relaxed text-muted-foreground">
        {t(MESSAGE[state], { machine: machineName })}
      </p>
      {showEmptyOpenForm ? (
        <form
          {...imeForm}
          data-remote-browser-empty-open-form=""
          onSubmit={(ev) => {
            ev.preventDefault();
            const input = ev.currentTarget.elements.namedItem("remote-url") as HTMLInputElement | null;
            onNavigateSubmit(input?.value ?? addressDraft ?? "");
          }}
          className="flex w-full max-w-sm items-center gap-1.5"
        >
          <input
            name="remote-url"
            type="text"
            defaultValue=""
            disabled={navigating}
            aria-label={t("browser.remote.openUrlHint", { machine: machineName })}
            placeholder={t("browser.remote.addressPlaceholder", { machine: machineName })}
            spellCheck={false}
            autoCapitalize="off"
            autoCorrect="off"
            className="h-8 min-w-0 flex-1 rounded-md border border-border bg-background px-2.5 text-xs text-foreground placeholder:text-muted-foreground/70 focus:border-ring focus:outline-none disabled:opacity-50"
          />
          <Button
            type="submit"
            size="sm"
            variant="default"
            disabled={navigating}
            data-remote-browser-open-url=""
          >
            {navigating
              ? t("browser.remote.opening", { machine: machineName })
              : t("browser.remote.openUrlAction")}
          </Button>
        </form>
      ) : null}
    </div>
  );
}
