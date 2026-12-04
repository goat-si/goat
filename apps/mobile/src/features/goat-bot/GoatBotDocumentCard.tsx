import type { GoatBotReplyRepository } from "@goat/client-runtime/goatBot";
import { useMemo, useState, type ReactNode } from "react";
import { Modal, Pressable, ScrollView, Text, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { useReduceMotionEnabled } from "../../lib/appState";
import { useScaledTextRole } from "../settings/appearance/useScaledTextRole";
import { goatBotDocumentOutline, goatBotDocumentSummary } from "./goatBotDocumentText";
import { GoatBotReplyCards } from "./GoatBotReplyCards";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";
import { useGoatBotCopyFeedback } from "./useGoatBotCopyFeedback";

type RenderText = (text: string, repository: GoatBotReplyRepository | null) => ReactNode;
const SPOKEN = {
  target: "document",
  copied: "Document copied",
  failed: "Couldn't copy the document",
};

/**
 * Under a long answer with a title and sections, as on web (W3-Chat): a card naming the document and
 * its parts, outlined all round, that opens the whole answer in a sheet to read and copy. Closing
 * the sheet returns to the conversation where it was.
 */
export function GoatBotDocumentCard(props: {
  /** The answer as the bot wrote it. */
  readonly text: string;
  /** Draws the answer's words the way the chat does, links included. */
  readonly renderText: RenderText;
}) {
  const label = useScaledTextRole("label");
  const caption = useScaledTextRole("caption");
  const outline = useMemo(() => goatBotDocumentOutline(props.text), [props.text]);
  const [open, setOpen] = useState(false);
  if (outline === null) return null;
  const summary = goatBotDocumentSummary(outline);
  return (
    <>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={`Open ${outline.title}`}
        accessibilityValue={{ text: summary }}
        accessibilityHint="Shows the whole answer to read and copy"
        onPress={() => setOpen(true)}
        className="min-h-[44px] flex-row items-center gap-2.5 self-start rounded-xl border border-border px-3 py-2"
        style={{ maxWidth: "88%" }}
      >
        <SymbolView name="doc.text" size={16} tintColorClassName="accent-icon-muted" />
        <View className="min-w-0 shrink">
          <Text numberOfLines={1} className="text-foreground" style={{ ...label, fontWeight: "600" }}>
            {outline.title}
          </Text>
          <Text numberOfLines={1} className="text-foreground-muted" style={caption}>
            {summary}
          </Text>
        </View>
        <Text className="text-foreground" style={label}>
          Open
        </Text>
      </Pressable>
      {open ? (
        <GoatBotDocumentViewer
          title={outline.title}
          text={props.text}
          renderText={props.renderText}
          onClose={() => setOpen(false)}
        />
      ) : null}
    </>
  );
}

/** The answer on a sheet of its own: its title, Copy, Close, and the words without chat bubbles. */
function GoatBotDocumentViewer(props: {
  readonly title: string;
  readonly text: string;
  readonly renderText: RenderText;
  readonly onClose: () => void;
}) {
  const label = useScaledTextRole("label");
  const reduceMotion = useReduceMotionEnabled();
  const { copied, copy } = useGoatBotCopyFeedback(SPOKEN);
  return (
    <Modal
      visible
      animationType={reduceMotion ? "none" : "slide"}
      presentationStyle="pageSheet"
      onRequestClose={props.onClose}
    >
      <MobileSheetSafeArea>
        <View className="flex-1 bg-screen">
          <View className="flex-row items-center gap-2 border-b border-border px-2 py-1">
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Close document"
              accessibilityHint="Returns to the conversation"
              onPress={props.onClose}
              className="min-h-[44px] min-w-[44px] justify-center px-2"
            >
              <Text className="text-foreground" style={label}>
                Close
              </Text>
            </Pressable>
            <Text
              accessibilityRole="header"
              numberOfLines={1}
              className="min-w-0 flex-1 text-center text-foreground"
              style={{ ...label, fontWeight: "600" }}
            >
              {props.title}
            </Text>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={copied ? "Copied" : "Copy document"}
              accessibilityHint="Copies the whole answer as the bot wrote it"
              onPress={() => void copy(props.text)}
              className="min-h-[44px] min-w-[44px] flex-row items-center gap-1.5 px-2"
            >
              <SymbolView
                name={copied ? "checkmark" : "doc.on.doc"}
                size={13}
                tintColorClassName="accent-icon-muted"
              />
              <Text className="text-foreground" style={label}>
                {copied ? "Copied" : "Copy"}
              </Text>
            </Pressable>
          </View>
          <ScrollView contentContainerStyle={{ paddingHorizontal: 16, paddingTop: 16, paddingBottom: 40 }}>
            <GoatBotReplyCards text={props.text} renderText={props.renderText} bare />
          </ScrollView>
        </View>
      </MobileSheetSafeArea>
    </Modal>
  );
}
