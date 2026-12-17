// One utterance, one block. Whatever the network does (token size, event order, late transcription), the person
// sees one block per thing that was said; line breaks come from CSS wrapping only. The person's words sit in a
// bubble at the end side, GOAT's are open prose at the start side; the speaker name is for screen readers.
// While the person is still speaking, the settled words show in full ink and the words the recognizer may still
// revise follow in muted ink, so the line grows in place instead of jumping. A speech model's repetition loop is shown
// once, and a settled line of the person's that is only a silence phantom (an invented video outro, a music note) is
// not shown. A settled line can be fixed in place (where the call takes typed input): the corrected words go to the
// model without ending the call.
import { memo, useState } from "react";
import { normalizeDisplay, type LiveUtterance } from "@goat2/client/live-transcript";
import { collapseRepeats, isSilencePhantom } from "@goat2/client/live-transcript/phantom";
import { useWebT } from "../i18n/index.ts";
import { StreamingWordReveal } from "../motion/StreamingWordReveal.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { liveCorrectionBinding, sendLiveVoiceCorrection } from "./liveVoiceCorrection.ts";
import { LiveTip } from "./LiveDock.tsx";
import { LiveIcon } from "./liveVoiceIcons.tsx";

function paragraphsOf(text: string, breaks: readonly number[]): string[] {
  if (breaks.length === 0) return [text];
  const out: string[] = [];
  let from = 0;
  for (const offset of breaks) {
    if (offset <= from || offset >= text.length) continue;
    out.push(text.slice(from, offset).trim());
    from = offset;
  }
  out.push(text.slice(from).trim());
  return out.filter((part) => part.length > 0);
}

/** The words after the settled part, spaced as the recognizer spaced them (a word still being spoken stays joined). */
function tentativeTail(text: string, held: string, source: string): string {
  const tail = held.replace(/\s+/gu, " ").trim();
  if (!tail) return "";
  const before = source.slice(0, Math.max(0, source.length - held.length));
  return text && (/\s$/u.test(before) || /^\s/u.test(held)) ? " " + tail : tail;
}

function CorrectionForm({ rowId, initial, onDone }: { readonly rowId: string; readonly initial: string; readonly onDone: (sent: boolean) => void }) {
  const t = useWebT();
  const [value, setValue] = useState(initial);
  // The call's binding when the editor opened: if the call moves on while the person types, the fix is not sent.
  const [binding] = useState(liveCorrectionBinding);
  const [focus] = useState(() => (node: HTMLInputElement | null) => {
    node?.focus();
    node?.select();
  });
  // An Enter that only confirms an IME composition (Korean, Japanese, Chinese) must not send the text.
  const imeForm = useImeSafeFormProps();
  const changed = value.trim().length > 0 && value.trim() !== initial.trim();
  return (
    <form
      {...imeForm}
      className="goat2-live-correct"
      data-live-correct-form=""
      /* An Escape owner (ui-state/escapeStack.ts): while the editor is open, Escape closes it, not the panel. */
      data-slot="live-correct-popup"
      onSubmit={(event) => {
        event.preventDefault();
        if (changed && sendLiveVoiceCorrection(value, binding, rowId)) onDone(true);
      }}
    >
      <input
        ref={focus}
        type="text"
        value={value}
        maxLength={3_900}
        aria-label={t("liveVoiceOrb.correctPlaceholder")}
        placeholder={t("liveVoiceOrb.correctPlaceholder")}
        data-live-correct-input=""
        onChange={(event) => setValue(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Escape" || isImeComposingEvent(event)) return;
          // Escape closes the editor only; the panel keeps its own Escape for collapsing.
          event.stopPropagation();
          onDone(false);
        }}
      />
      <div className="goat2-live-correct-actions">
        <button type="button" className="goat2-live-btn" onClick={() => onDone(false)}>
          {t("liveVoiceOrb.correctCancel")}
        </button>
        <button type="submit" className="goat2-live-btn goat2-live-btn-primary" disabled={!changed} data-live-correct-send="">
          {t("liveVoiceOrb.correctSend")}
        </button>
      </div>
    </form>
  );
}

export const LiveUtteranceBlock = memo(function LiveUtteranceBlock({
  item,
  assistantName,
  canCorrect = false,
}: {
  readonly item: LiveUtterance;
  readonly assistantName: string | null;
  /** The call takes typed input, so a settled line of the person's can be fixed in place. */
  readonly canCorrect?: boolean;
}) {
  const t = useWebT();
  const [showAll, setShowAll] = useState(false);
  const [correcting, setCorrecting] = useState(false);
  const [corrected, setCorrected] = useState(false);
  const full = showAll && item.folded;
  const spoken = full ? normalizeDisplay(item.source) : item.text;
  // Recognized speech only (the line's own provenance): typed lines, lines of unknown origin and GOAT's words are shown
  // as they are, also after the call ends.
  const heard = item.role === "user" && item.heard === true;
  const text = heard ? collapseRepeats(spoken) : spoken;
  const paragraphs = paragraphsOf(text, full ? [] : item.paragraphBreaks);
  const streaming = item.state === "streaming";
  const tail = item.role === "user" && item.state === "interim" ? tentativeTail(text, item.held, item.source) : "";
  const waiting = !text && !tail && (item.state === "interim" || streaming);
  const fixable = canCorrect && item.role === "user" && item.state === "final" && text.length > 0 && !corrected;
  if (heard && (item.state === "final" || item.state === "incomplete") && isSilencePhantom(text)) return null;
  if (correcting && fixable) {
    return (
      <div className="goat2-live-utterance" data-live-utterance="" data-role="user" data-state="correcting" lang={item.lang === "und" ? undefined : item.lang}>
        <CorrectionForm
          rowId={item.id}
          initial={text}
          onDone={(sent) => {
            setCorrecting(false);
            if (sent) setCorrected(true);
          }}
        />
      </div>
    );
  }
  return (
    <div
      className="goat2-live-utterance"
      data-live-utterance=""
      data-role={item.role}
      data-state={item.state}
      data-corrected={corrected ? "" : undefined}
      lang={item.lang === "und" ? undefined : item.lang}
    >
      <span className="goat2-live-sr">{item.role === "user" ? t("liveVoiceOrb.speakerYou") : assistantName || t("liveVoiceOrb.speakerAssistant")}</span>
      {item.folded && !showAll ? (
        <button type="button" className="goat2-live-link" data-live-show-earlier="" onClick={() => setShowAll(true)}>
          {t("liveVoiceOrb.showEarlier")}
        </button>
      ) : null}
      {waiting ? (
        <span className="goat2-live-utterance-waiting" aria-hidden="true">
          <i />
          <i />
          <i />
        </span>
      ) : null}
      {paragraphs.map((paragraph, index) => {
        const last = index === paragraphs.length - 1;
        return (
          <span key={index} className="goat2-live-utterance-paragraph">
            {last && item.role === "assistant" ? <StreamingWordReveal text={paragraph} active={streaming} /> : paragraph}
            {last && tail ? (
              <span className="goat2-live-utterance-tentative" data-live-tentative="">
                {tail}
              </span>
            ) : null}
            {last && streaming ? <span className="goat2-live-streaming-dot" aria-hidden="true" /> : null}
            {last && item.state === "interrupted" ? (
              <span className="goat2-live-cut-chip" data-live-cut="">
                {t("liveVoiceOrb.cutMarker")}
              </span>
            ) : null}
            {last && corrected ? (
              <span className="goat2-live-cut-chip" data-live-corrected="">
                {t("liveVoiceOrb.corrected")}
              </span>
            ) : null}
          </span>
        );
      })}
      {fixable ? (
        <LiveTip label={t("liveVoiceOrb.correctAction")}>
          <button type="button" className="goat2-live-correct-trigger" data-live-correct="" aria-label={t("liveVoiceOrb.correctAction")} onClick={() => setCorrecting(true)}>
            <LiveIcon name="pencil" size={16} />
          </button>
        </LiveTip>
      ) : null}
    </div>
  );
});
