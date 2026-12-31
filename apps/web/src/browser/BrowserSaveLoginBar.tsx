// Offers to save the login a person just used in a built-in browser tab. Electron main holds the password and sends the
// site, the user name and a state. Nothing shows until main has an offer for this tab, so other browser surfaces stay silent.
import { useState, useSyncExternalStore, type FormEvent, type KeyboardEvent } from "react";
import { CheckIcon, CopyIcon, LockIcon } from "../components/solar/index.tsx";
import { Button } from "../components/ui/button";
import type { Goat2LoginOffer, Goat2LoginOffersBridge } from "../components/preview/previewBridge";
import { useWebT, type WebTranslationKey } from "../i18n/index";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

const NO_OFFERS: ReadonlyArray<Goat2LoginOffer> = [];
const offersOf = new WeakMap<Goat2LoginOffersBridge, ReturnType<typeof createOffers>>();

/** The open offers of the app, shared by every tab and read from main as long as one tab listens. */
function createOffers(bridge: Goat2LoginOffersBridge) {
  const listeners = new Set<() => void>();
  let offers = NO_OFFERS;
  let off: (() => void) | undefined;
  const set = (next: ReadonlyArray<Goat2LoginOffer>) => {
    offers = next;
    for (const listener of listeners) listener();
  };
  const connect = () => {
    const heard = new Set<string>();
    const stop = bridge.onEvent((event) => {
      const id = event.type === "offer" ? event.offer.offerId : event.offerId;
      heard.add(id);
      const others = offers.filter(({ offerId }) => offerId !== id);
      set(event.type === "offer" ? [...others, event.offer] : others);
    });
    off = stop;
    // Main answers with what was open before this window listened. What an event said about an offer is newer.
    void bridge.list().then((open) => { if (off === stop) set([...open.filter(({ offerId }) => !heard.has(offerId)), ...offers]); }, () => undefined);
  };
  return {
    read: () => offers,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      if (listeners.size === 1) connect();
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0) return;
        off?.();
        off = undefined;
        offers = NO_OFFERS;
      };
    },
  };
}

const NEVER = () => () => undefined;
const none = () => NO_OFFERS;
const sharedOffers = (bridge: Goat2LoginOffersBridge) => {
  const shared = offersOf.get(bridge) ?? createOffers(bridge);
  offersOf.set(bridge, shared);
  return shared;
};

const siteOf = (origin: string): string => URL.parse(origin)?.host ?? origin;

function SaveLoginForm({ offer, bridge }: { readonly offer: Goat2LoginOffer; readonly bridge: Goat2LoginOffersBridge }) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  const [username, setUsername] = useState(offer.username);
  const [note, setNote] = useState<WebTranslationKey | null>(null);
  const [copied, setCopied] = useState(false);
  const busy = offer.state === "saving";
  const isUpdate = offer.update && username.trim() === offer.username;
  const isLocked = offer.state === "locked";

  const save = async () => {
    const result = await bridge.respond(offer.offerId, { action: "save", username, updateShownFor: isUpdate ? offer.username : null });
    if (result !== "locked" || !isLocked) return;
    if ((await bridge.unlock(t("browser.saveLogin.unlockReason"))) === "locked") setNote("browser.saveLogin.stillLocked");
  };
  const run = (work: () => Promise<unknown>) => {
    setNote(null);
    void work().catch(() => setNote("browser.saveLogin.failed"));
  };
  const dismiss = () => run(() => bridge.respond(offer.offerId, { action: "dismiss" }));
  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key !== "Escape" || isImeComposingEvent(event)) return;
    event.preventDefault();
    event.stopPropagation();
    dismiss();
  };
  const onSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!busy) run(save);
  };
  const copy = () => run(async () => {
    const done = await bridge.copyPassword(offer.offerId);
    setCopied(done);
    setNote(done ? "browser.saveLogin.copied" : "browser.saveLogin.copyFailed");
  });
  const status = note ?? (offer.state === "failed" ? "browser.saveLogin.failed" : isLocked ? "browser.saveLogin.locked" : null);

  return (
    <section
      aria-label={t("browser.saveLogin.aria")}
      data-browser-save-login={offer.state}
      onKeyDown={onKeyDown}
      className="border-b border-border bg-background px-3 py-1.5 text-[length:max(12px,0.75rem)] text-foreground"
    >
      <form {...imeForm} onSubmit={onSubmit} className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
        {/* In a narrow panel the question takes a row of its own. */}
        <span className="flex min-w-0 grow basis-72 items-start gap-2">
          <LockIcon aria-hidden="true" className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
          {/* The whole site shows, however long: a cut one could hide who asks. */}
          <span className="min-w-0 break-words [overflow-wrap:anywhere]">
            {t(isUpdate ? "browser.saveLogin.updateTitle" : "browser.saveLogin.title", { site: siteOf(offer.origin) })}
            {status ? <> <span role="status" className="text-muted-foreground">{t(status)}</span></> : null}
          </span>
        </span>
        <span className="flex min-w-0 items-center gap-1.5">
          <input
            type="text"
            value={username}
            maxLength={1_024}
            readOnly={busy}
            autoComplete="off"
            spellCheck={false}
            aria-label={t("browser.saveLogin.username")}
            placeholder={t("browser.saveLogin.username")}
            onChange={(event) => setUsername(event.target.value)}
            className="h-6 w-44 min-w-0 shrink rounded-md border border-input bg-background px-2 text-[length:max(12px,0.75rem)] text-foreground outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring"
          />
          {/* Stands for the password, so the button beside it is not taken for the user name's. Main never sends its length. */}
          <span aria-hidden="true" className="pl-1 tracking-wider text-muted-foreground select-none">••••••••</span>
          <Button type="button" size="icon-xs" variant="ghost" disabled={busy} aria-label={t("browser.saveLogin.copy")} title={t("browser.saveLogin.copy")} onClick={copy}>
            {copied ? <CheckIcon aria-hidden="true" /> : <CopyIcon aria-hidden="true" />}
          </Button>
        </span>
        <span className="ml-auto flex items-center gap-1.5">
          <Button type="button" size="xs" variant="ghost" disabled={busy} data-save-login-dismiss="" onClick={dismiss}>
            {t("browser.saveLogin.notNow")}
          </Button>
          <Button type="submit" size="xs" disabled={busy} data-save-login-submit="">
            {t(isLocked ? "browser.saveLogin.unlock" : isUpdate ? "browser.saveLogin.update" : "browser.saveLogin.save")}
          </Button>
        </span>
      </form>
    </section>
  );
}

export function BrowserSaveLoginBar({ tabId, bridge: given }: {
  readonly tabId: string | null;
  readonly bridge?: Goat2LoginOffersBridge | undefined;
}) {
  const bridge = given ?? window.goat2Desktop?.loginOffers;
  const shared = bridge ? sharedOffers(bridge) : null;
  const offers = useSyncExternalStore(shared?.subscribe ?? NEVER, shared?.read ?? none, none);
  const offer = tabId === null ? undefined : offers.find((open) => open.tabId === tabId);
  return offer && bridge ? <SaveLoginForm key={offer.offerId} offer={offer} bridge={bridge} /> : null;
}
