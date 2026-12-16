// One utterance, one block. Whatever the network does (token size, event order, late transcription), the person
// sees one block per thing that was said; line breaks come from CSS wrapping only. The person's words sit in a
// bubble at the end side, GOAT's are open prose at the start side; the speaker name is for screen readers.
import { memo, useState } from "react";
import { normalizeDisplay, type LiveUtterance } from "@goat2/client/live-transcript";
import { useWebT } from "../i18n/index.ts";
import { StreamingWordReveal } from "../motion/StreamingWordReveal.tsx";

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

export const LiveUtteranceBlock = memo(function LiveUtteranceBlock({
  item,
  assistantName,
}: {
  readonly item: LiveUtterance;
  readonly assistantName: string | null;
}) {
  const t = useWebT();
  const [showAll, setShowAll] = useState(false);
  const full = showAll && item.folded;
  const text = full ? normalizeDisplay(item.source) : item.text;
  const paragraphs = paragraphsOf(text, full ? [] : item.paragraphBreaks);
  const streaming = item.state === "streaming";
  const waiting = !text && (item.state === "interim" || streaming);
  return (
    <div
      className="goat2-live-utterance"
      data-live-utterance=""
      data-role={item.role}
      data-state={item.state}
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
            {last && streaming ? <span className="goat2-live-streaming-dot" aria-hidden="true" /> : null}
            {last && item.state === "interrupted" ? (
              <span className="goat2-live-cut-chip" data-live-cut="">
                {t("liveVoiceOrb.cutMarker")}
              </span>
            ) : null}
          </span>
        );
      })}
    </div>
  );
});
