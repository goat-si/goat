import { useId, useMemo, useState } from "react";
import { Image, Pressable, View } from "react-native";

import { FilePreviewLoading } from "./FilePreviewFeedback";
import { AppText } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { FilePreviewModal, type FilePreviewSource } from "../../components/FilePreviewModal";
import { PresentationSource } from "../../components/ui/NativePresentation";
import { useSafeGT } from "../../i18n/safeGT";
import { useMediaActions } from "../../state/mediaActions";
import { type MediaActionsSource } from "../../lib/mediaActionsSource";
import { MediaActionsMenu } from "../../components/MediaActionsMenu";

function ResolvedWorkspaceFileImagePreview(props: {
  readonly accessibilityLabel: string;
  readonly uri: string;
  readonly actionsSource?: MediaActionsSource;
  readonly onRetry: () => void;
}) {
  const gt = useSafeGT();
  const [loadError, setLoadError] = useState<string | null>(null);
  const [preview, setPreview] = useState<FilePreviewSource | null>(null);
  const sourceIdentifier = useId();
  const mediaActions = useMediaActions(props.actionsSource);
  const imageSource = useMemo(
    () => ({ uri: props.uri, cache: "default" as const }),
    [props.uri],
  );

  return (
    <View className="relative flex-1 bg-subtle">
      <MediaActionsMenu media={mediaActions} style={{ flex: 1 }}>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Open full-screen preview of {name}", {
            name: props.accessibilityLabel,
          })}
          accessibilityHint={
            mediaActions.actions.length > 0 ? gt("Touch and hold for media actions") : undefined
          }
          disabled={loadError !== null}
          className="flex-1 p-4 active:bg-subtle-strong"
          onPress={() =>
            setPreview({
              kind: "image",
              uri: props.uri,
              name: props.accessibilityLabel,
              sourceIdentifier,
              actionsSource: props.actionsSource,
            })
          }
        >
          <PresentationSource identifier={sourceIdentifier} style={{ flex: 1 }}>
            <Image
              accessible={false}
              source={imageSource}
              className="h-full w-full"
              resizeMode="contain"
              onLoadStart={() => setLoadError(null)}
              onError={(event) => {
                setLoadError(event.nativeEvent.error || gt("The image could not be rendered."));
              }}
            />
          </PresentationSource>
        </Pressable>
      </MediaActionsMenu>
      {loadError !== null ? (
        <View className="absolute inset-0 items-center justify-center gap-3 bg-card px-6">
          <EmptyState title={gt("Image unavailable")} detail={loadError} />
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Retry image")}
            onPress={props.onRetry}
            className="min-h-11 justify-center rounded-md border border-border bg-subtle px-4 active:bg-subtle-strong"
          >
            <AppText className="text-sm font-medium text-foreground">{gt("Retry image")}</AppText>
          </Pressable>
        </View>
      ) : null}
      <FilePreviewModal source={preview} onRequestClose={() => setPreview(null)} />
    </View>
  );
}

export function WorkspaceFileImagePreview(props: {
  readonly accessibilityLabel: string;
  readonly uri: string | null;
  readonly actionsSource?: MediaActionsSource;
  readonly onRetry: () => void;
}) {
  const gt = useSafeGT();
  if (props.uri === null) {
    return <FilePreviewLoading message={gt("Preparing image preview…")} background="card" />;
  }

  return (
    <ResolvedWorkspaceFileImagePreview
      accessibilityLabel={props.accessibilityLabel}
      uri={props.uri}
      actionsSource={props.actionsSource}
      onRetry={props.onRetry}
    />
  );
}
