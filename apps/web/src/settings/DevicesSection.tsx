// Settings › Machines › "Devices that can connect": Pair a device shows a QR code with expiry countdown,
// a phone that scanned it waits with its six-digit code until accepted or declined here, and paired phones are
// listed with Remove and Revoke all others. The QR text carries the invite secret and stays in local state only.
// Copy pairing link puts that text on the clipboard without showing it (#5622); a QR whose invite the host ended
// (replaced by goat2 connect invite, cancelled elsewhere) or that was made before a reconnect leaves the screen (#5642).
// An expired QR leaves a line that says so, with a button that makes a new code.
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactNode, type RefObject } from "react";
import type { PhoneInvite, PhoneRow } from "@goat2/contracts-rs";
import { directModeOf } from "@goat2/client";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { confirmDialog } from "../surfaces.ts";
import { V1QRCodeSvg } from "../surfaces.settings.ts";
import { useCloudAccountStore } from "../auth/cloudAccountClient.ts";
import { writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import { useClient } from "../host/HostProvider.tsx";
import { PAIRING_OUTCOME as OUTCOME, phoneCommandMessage as message, type PhonePairing, type PhonesFeed } from "../host/phones.ts";
import type { CommandResult } from "../host/wire.ts";
import { isAnonymousIdentity, useMachineIdentity } from "../identity/machineIdentity.ts";
import { SECURITY_RED } from "../fleet/machineActions.tsx";
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey, type WebTranslationVars } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import type { HostClient } from "../host/client.ts";
import { readLanConnections, waitForLanListener } from "./machines/lanConnectionsStore.ts";
import { OnboardingDiagnosticsBanner } from "./onboarding/OnboardingDiagnosticsBanner.tsx";
import { CARD_SURFACE } from "../cardSurface.ts";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

const FONT = 'var(--font-sans, -apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Inter", system-ui, sans-serif)';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const t = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box", color, fontFamily: FONT, fontSize: size, lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});
const BUTTON: CSSProperties = { all: "unset", alignItems: "center", borderRadius: "max(1px, calc(var(--radius-control) - 2px))", boxSizing: "border-box", cursor: "pointer", display: "flex", flexShrink: 0, gap: 6, height: 30, paddingInline: 12 };
const FRAMED: CSSProperties = { ...BUTTON, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset" };

const EMPTY_PHONES: PhonesFeed = { known: false, capacity: null, phones: null, pairings: [], ended: [], endedInvites: [], connection: 0, machineCheck: null, unavailable: null };

/** Why the last QR left the screen without a phone scanning it. */
interface InviteNotice {
  readonly kind: "expired" | "connectionLost" | "replaced" | "ended";
  readonly message: string;
}

interface PhonesClient {
  watchPhones(cb: (feed: PhonesFeed) => void): () => void;
}

interface PhonesStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => PhonesFeed | null;
}

const phoneStores = new WeakMap<PhonesClient, PhonesStore>();

function phonesStore(client: PhonesClient): PhonesStore {
  const existing = phoneStores.get(client);
  if (existing) return existing;
  let snapshot: PhonesFeed | null = null;
  const listeners = new Set<() => void>();
  let stop: (() => void) | null = null;
  const store: PhonesStore = {
    subscribe(notify) {
      listeners.add(notify);
      if (stop === null) {
        stop = client.watchPhones((feed) => {
          snapshot = feed;
          for (const listener of [...listeners]) listener();
        });
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size > 0 || stop === null) return;
        stop();
        stop = null;
        snapshot = null;
      };
    },
    getSnapshot() {
      return snapshot;
    },
  };
  phoneStores.set(client, store);
  return store;
}

export function usePhonesFeed(): PhonesFeed {
  const client = useClient();
  const store = phonesStore(client);
  const feed = useSyncExternalStore(store.subscribe, store.getSnapshot, () => null);
  return feed ?? EMPTY_PHONES;
}

/** "in 9:41" until the invite's expiry; null once it passed. */
function remaining(expiresAt: string, now: number): string | null {
  const ms = Date.parse(expiresAt) - now;
  if (!(ms > 0)) return null;
  const s = Math.ceil(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

const agoByLocale = new Map<WebLocale, Intl.RelativeTimeFormat>();
function since(at: string, now: number, locale: WebLocale): string {
  let ago = agoByLocale.get(locale);
  if (!ago) {
    ago = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    agoByLocale.set(locale, ago);
  }
  const minutes = Math.round((Date.parse(at) - now) / 60_000);
  if (Math.abs(minutes) < 60) return ago.format(minutes, "minute");
  const hours = Math.round(minutes / 60);
  return Math.abs(hours) < 48 ? ago.format(hours, "hour") : ago.format(Math.round(hours / 24), "day");
}

function formatPlatformLabel(raw: string): string {
  const lower = raw.trim().toLowerCase();
  if (lower === "ios") return "iOS";
  if (lower === "ipados") return "iPadOS";
  if (lower === "android") return "Android";
  if (lower === "macos") return "macOS";
  return raw;
}

function phoneLine(phone: PhoneRow, now: number, locale: WebLocale, webT: WebTranslate): string {
  const seen = phone.connected
    ? webT("settings.devices.connectedNow")
    : phone.lastSeenAt === undefined
      ? webT("settings.devices.pairedAgo", { time: since(phone.pairedAt, now, locale) })
      : webT("settings.devices.lastSeenAgo", { time: since(phone.lastSeenAt, now, locale) });
  return `${formatPlatformLabel(phone.platform)} · ${seen}`;
}

function Phone() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
      <rect x="6.5" y="2.5" width="11" height="19" rx="2.5" fill="none" stroke={INK} strokeWidth="1.75" />
      <path d="M10.5 18.5h3" fill="none" stroke={INK} strokeWidth="1.75" strokeLinecap="round" />
    </svg>
  );
}

function Waiting({ pairing, busy, onAnswer }: { readonly pairing: PhonePairing; readonly busy: boolean; readonly onAnswer: (accept: boolean) => void }) {
  const webT = useWebT();
  return (
    <div data-phone-pairing={pairing.pairingId} style={{ alignItems: "center", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", gap: 12, paddingBlock: 12, paddingInline: 14 }}>
      <Phone />
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <div style={t(13, 18, INK, 500)}>{webT("settings.devices.wantsToConnect", { name: pairing.name })}</div>
        <div style={t(12, 16, MUTED)}>{webT("settings.devices.acceptCodeDetail", { platform: formatPlatformLabel(pairing.platform) })}</div>
      </div>
      <div aria-label={webT("settings.devices.pairingCodeAria")} style={{ ...t(20, 24, INK, 600), fontVariantNumeric: "tabular-nums", letterSpacing: 2 }}>{`${pairing.code.slice(0, 3)} ${pairing.code.slice(3)}`}</div>
      <button type="button" disabled={busy} onClick={() => onAnswer(false)} style={{ ...BUTTON, ...t(13, 16, MUTED), opacity: busy ? 0.5 : 1 }}>{webT("settings.devices.decline")}</button>
      <button type="button" disabled={busy} onClick={() => onAnswer(true)} style={{ ...FRAMED, ...t(13, 16, INK, 500), opacity: busy ? 0.5 : 1 }}>{webT("settings.devices.accept")}</button>
    </div>
  );
}

const noSubscribe = () => () => {};
const noTime = () => 0;
const everySecond = (changed: () => void) => visibleInterval(changed, 1000);
const thisSecond = () => Math.floor(Date.now() / 1000) * 1000;

/** Cancels on the host the QR still on screen, and abandons a wait for Pen's listener (Cancel and leaving the page). */
function cancelShownInvite(client: HostClient, offerWait: RefObject<AbortController | null>, openInviteRef: RefObject<string | null>): void {
  offerWait.current?.abort();
  offerWait.current = null;
  const inviteId = openInviteRef.current;
  openInviteRef.current = null;
  if (inviteId !== null) void client.command({ type: "cancel_phone_invite", inviteId });
}

/** The live section; `unavailable` is what shows while the host serves no phones (`host_status.phones` absent). */
export function DevicesSection({ unavailable }: { readonly unavailable: ReactNode }) {
  const client = useClient();
  const locale = useWebLocale();
  const webT = useWebT();
  const feed = usePhonesFeed();
  // Without a GOAT account (PRD part10 done condition 3) the phone dials this machine over Tailscale and nothing pushes
  // to it: the QR says both. Unknown until the host answered identity_read, and then nothing is said.
  const accountless = isAnonymousIdentity(useMachineIdentity().state);
  const anonymous = accountless === true;
  const cloudAccount = useCloudAccountStore(false);
  const waitlistNoRelay =
    cloudAccount.data?.authenticated === true &&
    cloudAccount.data.earlyAccess !== null &&
    cloudAccount.data.earlyAccess.relayAllowed === false;
  // Without an account this machine has no relay, so a phone reaches it only over Pen's direct listener on Tailscale
  // or this network, which stays closed until the person turns connections on (docs/design/pen-lan-off.md rule 1;
  // never on Windows, rule 3). Pairing then offers that choice instead of failing with the host's no-path refusal.
  const [offer, setOffer] = useState<"lan" | "windows" | null>(null);
  // The wait for Pen's listener after "Turn on and pair": Cancel and leaving the page abort it, so no invite follows.
  const offerWait = useRef<AbortController | null>(null);
  const [invite, setInvite] = useState<PhoneInvite | null>(null);
  // The connection the shown QR was made under: after a reconnect its invite may have ended unseen.
  const [inviteConnection, setInviteConnection] = useState(0);
  const connectionRef = useLatestRef(feed.connection);
  const [inviteNotice, setInviteNotice] = useState<InviteNotice | null>(null);
  const sectionRef = useRef<HTMLElement>(null);
  // Copy pairing link's outcome, for the QR it was made for only.
  const [copied, setCopied] = useState<{ readonly inviteId: string; readonly ok: boolean } | null>(null);
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [note, setNote] = useState<string | null>(null);
  // A clock only while a QR is shown (its countdown); the list's "Last seen" reads the time of the last render.
  const now = useSyncExternalStore(invite === null ? noSubscribe : everySecond, invite === null ? noTime : thisSecond);
  // The phone that scanned this QR is waiting (or done): the QR has served its purpose.
  const scanned = invite !== null && (feed.pairings.some((p) => p.inviteId === invite.inviteId) || feed.ended.some((e) => e.inviteId === invite.inviteId));
  const left = invite === null ? null : remaining(invite.expiresAt, now);
  // The host said this QR's invite stopped pairing, or the QR was made before the connection the feed is on now.
  const inviteEnd = invite === null ? undefined : feed.endedInvites.find((e) => e.inviteId === invite.inviteId);
  const staleConnection = invite !== null && inviteConnection !== feed.connection;
  if (invite !== null && (scanned || left === null || inviteEnd !== undefined || staleConnection)) {
    setInvite(null);
    const action = webT("settings.devices.pairDevice");
    // The countdown and the host's "expired" can come in either order: the first one clears the invite.
    if (scanned) setInviteNotice(null);
    else if (left === null || inviteEnd?.reason === "expired") setInviteNotice({ kind: "expired", message: webT("settings.devices.inviteExpired") });
    else if (staleConnection) setInviteNotice({ kind: "connectionLost", message: webT("settings.devices.inviteConnectionLost", { action }) });
    else if (inviteEnd?.reason === "replaced") setInviteNotice({ kind: "replaced", message: webT("settings.devices.inviteReplaced", { action }) });
    else setInviteNotice({ kind: "ended", message: webT("settings.devices.inviteEnded", { action }) });
  }
  // With every place taken no new code can be made, so a line that offers one goes away.
  if (inviteNotice !== null && feed.capacity !== null && (feed.phones?.length ?? 0) >= feed.capacity.max) setInviteNotice(null);
  // A QR still on screen and not yet scanned is cancelled on the host when the person presses Cancel or leaves the page.
  const openInviteRef = useLatestRef<string | null>(invite !== null && !scanned && left !== null && inviteEnd === undefined && !staleConnection ? invite.inviteId : null);
  const cancelInvite = () => cancelShownInvite(client, offerWait, openInviteRef);
  // Leaving the page cancels too. The page mounts again for another client (HostProvider keys its tree by it).
  const [attachSection] = useState(() => (section: HTMLElement | null) => {
    sectionRef.current = section;
    return () => {
      sectionRef.current = null;
      cancelShownInvite(client, offerWait, openInviteRef);
    };
  });
  // How a pairing this view showed ended (accepted needs no line: the phone joins the list); older endings stay quiet.
  // The pairings this view has shown, and the ending it last looked at: both settled during render, before the note.
  const [shown, setShown] = useState<ReadonlySet<string>>(() => new Set(feed.pairings.map((pairing) => pairing.pairingId)));
  const unseen = feed.pairings.filter((pairing) => !shown.has(pairing.pairingId));
  const shownNow = unseen.length === 0 ? shown : new Set([...shown, ...unseen.map((pairing) => pairing.pairingId)]);
  if (shownNow !== shown) {
    setShown(shownNow);
    // A phone that scanned in the last second can arrive after this page's countdown ended: its code did work.
    setInviteNotice(null);
  }
  const lastEnd = feed.ended.at(-1);
  const [seenEnd, setSeenEnd] = useState<typeof lastEnd>(undefined);
  if (seenEnd !== lastEnd) {
    setSeenEnd(lastEnd);
    if (lastEnd !== undefined && shownNow.has(lastEnd.pairingId)) setNote(OUTCOME[lastEnd.outcome] ?? null);
  }
  // oxlint-disable-next-line goat/react-effect-budget -- clears active QR invite when host stops serving phones
  useEffect(() => { if (feed.capacity === null) setInvite(null); }, [feed.capacity]);

  if (feed.capacity === null) return <>{unavailable}</>;
  const phones = feed.phones ?? [];
  const max = feed.capacity.max;
  const run = async (key: string, send: () => Promise<CommandResult>) => {
    setNote(null);
    setBusy((s) => new Set(s).add(key));
    const text = message(await send());
    setBusy((s) => { const n = new Set(s); n.delete(key); return n; });
    if (text !== null) setNote(text);
  };
  // An invite made after the page went away (or the person cancelled) has no QR on screen: it is cancelled on the host.
  const createInvite = async (signal: AbortSignal): Promise<CommandResult> => {
    // The connection the create went out on: an answer that arrives after a reconnect belongs to the older one, whose
    // invite ends the new feed may never hear about.
    const sentOn = connectionRef.current;
    const result = await client.command({ type: "create_phone_invite" });
    const made = result.ok ? result.value?.phoneInvite : undefined;
    if (signal.aborted) {
      if (made) void client.command({ type: "cancel_phone_invite", inviteId: made.inviteId });
      return result;
    }
    if (made) {
      setInviteConnection(sentOn);
      setInviteNotice(null);
      setCopied(null);
      setInvite(made);
    }
    return result;
  };
  // The link goes to the clipboard only; it is never rendered, logged or put in diagnostics (it is the invite secret).
  const copyLink = (shown: PhoneInvite) => {
    const settle = (ok: boolean) => setCopied({ inviteId: shown.inviteId, ok });
    let write: Promise<void>;
    try {
      write = writeClipboardText(shown.qr);
    } catch {
      settle(false);
      return;
    }
    write.then(() => settle(true), () => settle(false));
  };
  // Each pairing attempt owns offerWait's controller; Cancel, a new attempt and leaving the page abort it.
  const startAttempt = () => {
    offerWait.current?.abort();
    const attempt = new AbortController();
    offerWait.current = attempt;
    return attempt;
  };
  const endAttempt = (attempt: AbortController) => {
    if (offerWait.current === attempt) offerWait.current = null;
  };
  // One pairing at a time, from the status read through Turn on and pair to the invite (review r2): a second invite
  // would replace the first at the host and leave a dead QR.
  const pairing = busy.has("status") || busy.has("lan") || busy.has("invite");
  const setBusyKey = (key: string, on: boolean) => setBusy((s) => {
    const n = new Set(s);
    if (on) n.add(key); else n.delete(key);
    return n;
  });
  const pair = () => void (async () => {
    if (pairing) return;
    setNote(null);
    setInviteNotice(null);
    const attempt = startAttempt();
    // This connection's status, never the feed's null between a reconnect and the host's first status.
    setBusyKey("status", true);
    const read = await readLanConnections(client, undefined, attempt.signal);
    setBusyKey("status", false);
    if (read.kind === "aborted") return;
    if (read.kind === "timeout") {
      endAttempt(attempt);
      setNote(webT("settings.devices.statusWait"));
      return;
    }
    const lan = read.lan;
    // An identity not read yet counts as no account, and a signed-in waitlist user also has no relay yet.
    const needsDirectPath = accountless !== false || waitlistNoRelay;
    if (needsDirectPath && lan !== null) {
      // Respect DirectMode::Tailnet as well as LAN: never block or overwrite Tailnet direct with lanConnections: true.
      // Only a saved direct mode ("lan" or "tailnet") counts; a temporary Add a machine lease or undecided setting does not.
      const savedMode = directModeOf(lan);
      const directSavedOn = savedMode === "lan" || savedMode === "tailnet";
      const blocked = lan.relayOnly
        ? (directSavedOn ? null : anonymous || waitlistNoRelay ? "windows" : null)
        : directSavedOn
          ? null
          : "lan";
      if (blocked !== null) {
        endAttempt(attempt);
        setOffer(blocked);
        return;
      }
    }
    setOffer(null);
    await run("invite", () => createInvite(attempt.signal));
    endAttempt(attempt);
  })();
  // The button leaves with its line, so keyboard focus moves to the section instead of falling to the page.
  const pairAgain = () => {
    sectionRef.current?.focus({ preventScroll: true });
    pair();
  };
  // The person's choice, saved as the same setting as Settings › Machines, so it outlives the pairing and the phone
  // keeps reaching this machine. The invite waits for Pen's listener: one made before names no address.
  const turnOnAndPair = () => void run("lan", async () => {
    const wait = startAttempt();
    const saved = await client.updateSettings({ lanConnections: true });
    if (!saved.ok || wait.signal.aborted) return saved;
    const listener = await waitForLanListener(client, undefined, wait.signal);
    if (listener.kind === "aborted") return saved;
    if (listener.kind !== "listening") {
      endAttempt(wait);
      setNote(listener.kind === "failed" ? webT("settings.devices.lanFailed", { message: listener.message }) : webT("settings.devices.lanTimeout"));
      return saved;
    }
    setOffer(null);
    const result = await createInvite(wait.signal);
    endAttempt(wait);
    return result;
  });
  const remove = (targets: readonly PhoneRow[], question: string) => {
    void confirmDialog(question, { variant: "destructive" }).then((confirmed) => {
      if (confirmed) void run("remove", () => client.command({ type: "remove_phones", phoneIds: targets.map((p) => p.id) }));
    });
  };
  return (
    <section ref={attachSection} tabIndex={-1} aria-label={webT("settings.devices.title")} data-phones="" style={{ display: "flex", flexDirection: "column", gap: 8, outline: "none" }}>
      <div style={{ alignItems: "center", display: "flex", height: 24, justifyContent: "space-between" }}>
        <div style={{ alignItems: "baseline", display: "flex", gap: 8 }}>
          <div style={t(13, 18, INK, 600)}>{webT("settings.devices.title")}</div>
          <div style={{ ...t(12, 16, FAINT), fontVariantNumeric: "tabular-nums" }}>{webT("settings.devices.countOfMax", { count: phones.length, max })}</div>
        </div>
        <div style={{ display: "flex", gap: 6 }}>
          {phones.length > 0
            ? <button type="button" disabled={busy.has("remove")} style={{ ...BUTTON, ...t(13, 16, MUTED) }}
              onClick={() => remove(phones, phones.length === 1 ? webT("settings.devices.confirmRevokeOne") : webT("settings.devices.confirmRevokeMany", { count: phones.length }))}>{webT("settings.devices.revokeAllOthers")}</button>
            : null}
          <button type="button" data-devices-pair="" disabled={pairing || phones.length >= max} onClick={pair}
            style={{ ...FRAMED, ...t(13, 16, INK, 500), opacity: pairing || phones.length >= max ? 0.5 : 1 }}>
            <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}><path d="M12 5v14M5 12h14" fill="none" stroke={INK} strokeWidth="1.5" strokeLinecap="round" /></svg>
            {webT("settings.devices.pairDevice")}
          </button>
        </div>
      </div>
      <div style={{ ...CARD_SURFACE, display: "flex", flexDirection: "column", overflow: "clip" }}>
        {offer === "lan" && invite === null ? (
          <div data-phone-lan-offer="" style={{ borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", flexDirection: "column", gap: 8, padding: 14 }}>
            <div style={t(13, 18, INK, 500)}>{webT("settings.devices.lanOfferTitle")}</div>
            <div style={t(12, 16, MUTED)}>{webT("settings.devices.lanOfferLine")}</div>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
              <button type="button" data-phone-lan-offer-accept="" disabled={busy.has("lan")} onClick={turnOnAndPair}
                style={{ ...FRAMED, ...t(13, 16, INK, 500), opacity: busy.has("lan") ? 0.5 : 1 }}>{webT("settings.devices.lanOfferAction")}</button>
              <button type="button" data-phone-lan-offer-cancel="" onClick={() => { offerWait.current?.abort(); setOffer(null); setNote(null); }}
                style={{ ...BUTTON, ...t(13, 16, MUTED) }}>{webT("settings.devices.cancel")}</button>
            </div>
          </div>
        ) : offer === "windows" ? (
          <div data-phone-windows-sign-in="" style={{ ...t(12, 16, MUTED), borderBottom: "1px solid var(--goat2-line, #F0F0F0)", paddingBlock: 12, paddingInline: 14 }}>
            {webT("settings.devices.windowsSignIn")}
          </div>
        ) : null}
        {invite !== null && left !== null ? (
          <div data-phone-invite="" style={{ alignItems: "center", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", gap: 16, padding: 14 }}>
            <V1QRCodeSvg value={invite.qr} size={148} level="M" marginSize={1} title={webT("settings.devices.qrTitle")} />
            <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 4 }}>
              <div style={t(13, 18, INK, 500)}>{webT("settings.devices.scanTitle")}</div>
              <div style={t(12, 16, MUTED)}>{webT("settings.devices.scanDetail")}</div>
              {anonymous ? (
                <div data-phone-invite-no-account="" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                  <div style={t(12, 16, MUTED)}>{webT("settings.devices.anonTailscale")}</div>
                  <div style={t(12, 16, MUTED)}>{webT("settings.devices.anonAlerts")}</div>
                </div>
              ) : null}
              <div role="timer" style={{ ...t(12, 16, FAINT), fontVariantNumeric: "tabular-nums" }}>{webT("settings.devices.expiresIn", { time: left })}</div>
              <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, marginTop: 4 }}>
                <button type="button" data-phone-invite-copy="" onClick={() => copyLink(invite)} style={{ ...FRAMED, ...t(12, 16, INK, 500), gap: 5, height: 26, paddingInline: 10 }}>
                  <svg width="13" height="13" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
                    <rect x="9" y="9" width="11" height="11" rx="2" fill="none" stroke="currentColor" strokeWidth="1.75" />
                    <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
                  </svg>
                  {webT("settings.devices.copyLink")}
                </button>
                {copied !== null && copied.inviteId === invite.inviteId ? (
                  <span role="status" data-phone-invite-copy-status={copied.ok ? "copied" : "failed"} style={t(12, 16, MUTED)}>
                    {webT(copied.ok ? "settings.devices.linkCopied" : "settings.devices.copyLinkFailed")}
                  </span>
                ) : null}
              </div>
            </div>
            <button type="button" onClick={() => { cancelInvite(); setInvite(null); }} style={{ ...BUTTON, ...t(13, 16, MUTED) }}>{webT("settings.devices.cancel")}</button>
          </div>
        ) : null}
        {invite === null && inviteNotice !== null ? (
          <div data-phone-invite-notice={inviteNotice.kind} style={{ alignItems: "center", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", flexWrap: "wrap", gap: 12, paddingBlock: 12, paddingInline: 14 }}>
            <div role="status" style={{ ...t(12, 16, MUTED), flex: "1 1 200px", minWidth: 0 }}>
              {inviteNotice.kind === "expired" ? webT("settings.devices.inviteExpired") : inviteNotice.message}
            </div>
            {inviteNotice.kind === "expired" ? (
              <button type="button" data-phone-invite-again="" disabled={pairing || phones.length >= max} onClick={pairAgain}
                style={{ ...FRAMED, ...t(13, 16, INK, 500), opacity: pairing || phones.length >= max ? 0.5 : 1 }}>{webT("settings.devices.inviteGenerateNew")}</button>
            ) : null}
          </div>
        ) : null}
        {feed.pairings.map((pairing) => (
          <Waiting key={pairing.pairingId} pairing={pairing} busy={busy.has(pairing.pairingId)}
            onAnswer={(accept) => void run(pairing.pairingId, () => client.command({ type: "answer_phone_pairing", pairingId: pairing.pairingId, accept }))} />
        ))}
        {phones.map((phone) => (
          <div key={phone.id} data-phone={phone.id} style={{ alignItems: "center", borderBottom: "1px solid var(--goat2-line, #F0F0F0)", display: "flex", gap: 12, paddingBlock: 12, paddingInline: 14 }}>
            <Phone />
            <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
              <div style={{ ...t(13, 18, INK, 500), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{phone.name}</div>
              <div style={t(12, 16, MUTED)}>{phoneLine(phone, Date.now(), locale, webT)}</div>
            </div>
            <button type="button" disabled={busy.has("remove")} style={{ ...BUTTON, ...t(13, 16, SECURITY_RED, 500) }}
              onClick={() => remove([phone], webT("settings.devices.confirmRemove", { name: phone.name }))}>{webT("settings.devices.removeAction")}</button>
          </div>
        ))}
        {invite === null && offer === null && feed.pairings.length === 0 && phones.length === 0
          ? <div style={{ ...t(12, 16, FAINT), paddingBlock: 12, paddingInline: 14 }}>{feed.phones === null ? (feed.unavailable ?? webT("settings.devices.reading")) : webT("settings.devices.empty")}</div>
          : null}
        {note === null ? null : (
          <div style={{ paddingBlock: 10, paddingInline: 14 }}>
            <OnboardingDiagnosticsBanner
              error={note}
              stage="pairing"
              primaryDataAttr="data-devices-error"
              preserveRawMessage
              onDismiss={() => setNote(null)}
            />
          </div>
        )}
      </div>
    </section>
  );
}
