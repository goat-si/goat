import { useGT } from "gt-react";
import type { TurnFoldStatus } from "./MessagesTimeline.logic";
import { localizeDurationText } from "../../durationText.ts";
import { useWebLocale } from "../../i18n/index.ts";

export function TurnFoldLabel({
  status,
  duration: englishDuration,
}: {
  status: TurnFoldStatus;
  duration: string | null;
}) {
  const gt = useGT();
  const locale = useWebLocale();
  const duration = englishDuration === null ? null : localizeDurationText(englishDuration, locale);
  switch (status) {
    case "stopped":
      return duration
        ? gt("You stopped after {duration}", { duration })
        : gt("You stopped this response");
    case "continued":
      return duration ? gt("Continued for {duration}", { duration }) : gt("Continued");
    case "worked":
      return duration ? gt("Worked for {duration}", { duration }) : gt("Worked");
  }
}
