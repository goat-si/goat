// The line of a message whose host sent no preview, made here from the call's own text. Loaded only for such a message:
// today's hosts send the line with secrets taken out.
import { crossThreadPreview } from "@goat2/client/bot-input-notice";
import { redactSecretText } from "@goat2/client/secret-text";

export default function SentTextPreview({ text, fallback }: { readonly text: string; readonly fallback: string }) {
  return crossThreadPreview(redactSecretText(text)).normalize("NFC") || fallback;
}
