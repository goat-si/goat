import { Button } from "./ui/Button";
import * as Dialog from "./ui/Dialog";
import { useEffect, useEffectEvent } from "react";
import { View } from "react-native";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer } from "./ui/AdaptiveSheetContainer";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { openAttachmentInViewer } from "../lib/attachmentDownload";
import { useSafeGT } from "../i18n/safeGT";
import { useMediaActions } from "../state/mediaActions";
import type { FilePreviewViewerProps, ResolvedFilePreviewSource } from "./FilePreviewModal.types";
import { MediaImagePreview } from "./MediaImagePreview";
import { PdfPreview } from "./PdfPreview";
import { ControlPill } from "./ui/ControlPill";
import { AppText as Text } from "./ui/AppText";

function PdfDocumentPreview(props: {
  readonly source: ResolvedFilePreviewSource;
  readonly onRequestClose: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const media = useMediaActions(props.source.actionsSource);
  const save = media.actions.find((action) => action.id === "save");
  return (
    <AdaptiveSheetContainer
      kind="document"
      className="flex-1 bg-card"
      animationType="slide"
      onRequestClose={props.onRequestClose}
      statusBarTranslucent
      navigationBarTranslucent
    >
      <View
        className="flex-1 bg-card"
        style={{ paddingTop: insets.top, paddingBottom: insets.bottom }}
      >
        <View className="flex-row items-center gap-3 border-b border-border px-4 py-2">
          <Text className="flex-1 font-goat-semibold text-foreground" numberOfLines={1}>
            {props.source.name ?? "PDF"}
          </Text>
          {save ? (
            <ControlPill
              icon="square.and.arrow.up"
              accessibilityLabel={gt("Save or share")}
              disabled={save.disabled || media.sharing}
              onPress={save.run}
            />
          ) : null}
          <ControlPill label={gt("Close")} variant="pill" onPress={props.onRequestClose} />
        </View>
        <PdfPreview uri={props.source.uri} />
      </View>
    </AdaptiveSheetContainer>
  );
}

function DocumentPreview(props: {
  readonly source: ResolvedFilePreviewSource;
  readonly onRequestClose: () => void;
  readonly onOpenError?: (error: unknown) => void;
}) {
  const gt = useSafeGT();
  const { uri, name } = props.source;
  const resolveDocumentName = useEffectEvent(() => name ?? gt("Document"));
  const onRequestClose = useEffectEvent(props.onRequestClose);
  const onOpenError = useEffectEvent((error: unknown) => {
    if (props.onOpenError) props.onOpenError(error);
    else
      Dialog.alert(
        gt("Could not open document"),
        gt("A compatible viewer must be installed. Check your connection and try again."),
      );
  });
  useEffect(() => {
    const controller = new AbortController();
    const input = {
      uri,
      attachment: {
        name: resolveDocumentName(),
        mimeType:
          props.source.mimeType ??
          (props.source.kind === "pdf" ? "application/pdf" : "application/octet-stream"),
      },
      signal: controller.signal,
    };
    const opened = openAttachmentInViewer(input);
    void opened
      .catch((error: unknown) => {
        if (!controller.signal.aborted) onOpenError(error);
      })
      .finally(() => {
        if (!controller.signal.aborted) onRequestClose();
      });
    return () => controller.abort();
  }, [uri, name, props.source.mimeType, props.source.kind]);
  return (
    <AdaptiveSheetContainer
      layout="window"
      transparent
      statusBarTranslucent
      navigationBarTranslucent
      animationType="fade"
      onRequestClose={props.onRequestClose}
    >
      <View className="flex-1 bg-backdrop">
        <AdaptiveOverlayFrame className="items-center justify-center p-6">
        <View className="w-full max-w-sm gap-4 rounded-2xl bg-sheet-solid p-6">
          <Text className="font-goat-semibold text-foreground">{gt("Opening document…")}</Text>
          <Text className="text-foreground-muted" numberOfLines={2}>
            {name ?? gt("Document")}
          </Text>
          <View className="items-end">
            <Button label={gt("Cancel")} tone="text" onPress={props.onRequestClose} />
          </View>
        </View>
        </AdaptiveOverlayFrame>
      </View>
    </AdaptiveSheetContainer>
  );
}

export function supportsProgressiveFilePreview() {
  return false;
}

export function FilePreview(props: FilePreviewViewerProps) {
  const { source } = props;
  if ("images" in source) return null;
  if (source.kind === "pdf") return <PdfDocumentPreview {...props} source={source} />;
  if (source.kind !== "image") return <DocumentPreview {...props} source={source} />;
  return <MediaImagePreview {...props} source={source} />;
}
