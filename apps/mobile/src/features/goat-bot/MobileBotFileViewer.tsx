import type { ChannelBotArtifact, EnvironmentId } from "@goat2/contracts";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Image, Pressable, Text, View } from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";

import { useSafeGT } from "../../i18n/safeGT";
import { type ImagePreview, openBotLibraryFile } from "./openBotLibraryFile";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";

const withoutKey = (record: Readonly<Record<string, string>>, key: string) =>
  Object.fromEntries(Object.entries(record).filter(([entry]) => entry !== key));
const NO_MESSAGES: Readonly<Record<string, string>> = {};

interface Scoped<T> {
  readonly scope: string;
  readonly value: T;
}

/**
 * Opens GOAT Bot's Library files the one way the app does: an image in the viewer this hook
 * draws, any other file in the share sheet, and a failure as a message by its path. The Library
 * and the chat's file cards share it. Everything belongs to `scope` (the chat, or the Library's
 * server): when it changes or the owner unmounts, reads stop, the viewer closes and its copy goes.
 */
export function useBotFileOpener(
  environmentId: EnvironmentId | null,
  botName: string,
  scope: string = JSON.stringify([environmentId]),
): {
  readonly open: (file: ChannelBotArtifact) => Promise<void>;
  readonly opening: string | null;
  readonly messages: Readonly<Record<string, string>>;
  readonly viewer: ReactNode;
  /** An image is shown over the screen that owns this opener. */
  readonly covered: boolean;
} {
  const gt = useSafeGT();
  // Each is kept with the scope it belongs to and shows only while that scope is current.
  const [openingIn, setOpening] = useState<Scoped<string> | null>(null);
  const [messagesIn, setMessages] = useState<Scoped<Readonly<Record<string, string>>> | null>(null);
  const [previewIn, setPreview] = useState<Scoped<ImagePreview> | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const opening = openingIn?.scope === scope ? openingIn.value : null;
  const messages = messagesIn?.scope === scope ? messagesIn.value : NO_MESSAGES;
  const preview = previewIn?.scope === scope ? previewIn.value : null;
  const lifetime = useRef<{ readonly scope: string; readonly controller: AbortController } | null>(
    null,
  );
  const previewRef = useRef<ImagePreview | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Reads and cache copies outlive a render; stop the read and drop an unshared copy when the scope changes or the owner goes away.
  useEffect(() => {
    const controller = new AbortController();
    lifetime.current = { scope, controller };
    return () => {
      controller.abort();
      previewRef.current?.file.dispose();
      previewRef.current = null;
    };
  }, [scope]);
  const show = (next: ImagePreview | null) => {
    previewRef.current = next;
    setPreviewError(null);
    setPreview(next === null ? null : { scope, value: next });
  };
  const closePreview = () => {
    previewRef.current?.file.dispose();
    show(null);
  };
  const open = async (file: ChannelBotArtifact) => {
    // A tap rendered for another scope than the one still current opens nothing.
    const life = lifetime.current;
    const signal = life?.scope === scope ? life.controller.signal : undefined;
    if (environmentId === null || signal === undefined || signal.aborted) return;
    // Each open clears only its own mark, so one stopped by a chat change leaves nothing behind.
    const mark = { scope, value: file.relativePath };
    setOpening(mark);
    setMessages((current) => ({
      scope,
      value: withoutKey(current?.scope === scope ? current.value : NO_MESSAGES, file.relativePath),
    }));
    const result = await openBotLibraryFile(environmentId, file.relativePath, signal, botName);
    setOpening((current) => (current === mark ? null : current));
    if (signal.aborted) {
      if (result.kind === "image") result.preview.file.dispose();
      return;
    }
    if (result.kind === "image") show(result.preview);
    else if (result.kind === "message")
      setMessages((current) => ({
        scope,
        value: {
          ...(current?.scope === scope ? current.value : NO_MESSAGES),
          [file.relativePath]: result.message,
        },
      }));
  };
  const viewer = (
    <AdaptiveSheetContainer
      kind="document"
      className="flex-1 bg-screen"
      visible={preview !== null}
      statusBarTranslucent
      navigationBarTranslucent
      animationType="slide"
      presentationStyle="pageSheet"
      onRequestClose={closePreview}
    >
      <MobileSheetSafeArea>
        <View className="flex-1 gap-3 bg-screen px-4 pt-4">
          <View className="flex-row gap-4">
            <Pressable
              accessibilityRole="button"
              onPress={closePreview}
              className="min-h-[44px] min-w-[44px] justify-center px-2"
            >
              <Text className="text-foreground">{gt("Close")}</Text>
            </Pressable>
            <Pressable
              accessibilityRole="button"
              onPress={() => {
                const signal = lifetime.current?.controller.signal;
                if (!preview || !signal) return;
                setPreviewError(null);
                void preview.file.share(signal).catch((error: unknown) => {
                  if (!signal.aborted)
                    setPreviewError(
                      error instanceof Error
                        ? error.message
                        : gt("Could not open the share sheet. Try again."),
                    );
                });
              }}
              className="min-h-[44px] min-w-[44px] justify-center px-2"
            >
              <Text className="text-foreground">{gt("Share")}</Text>
            </Pressable>
          </View>
          {previewError !== null ? (
            <Text accessibilityRole="alert" className="text-danger-foreground">
              {previewError}
            </Text>
          ) : null}
          {preview ? (
            <Image
              source={{ uri: preview.file.uri }}
              accessibilityLabel={preview.name}
              resizeMode="contain"
              className="flex-1"
            />
          ) : null}
        </View>
      </MobileSheetSafeArea>
    </AdaptiveSheetContainer>
  );
  return { open, opening, messages, viewer, covered: preview !== null };
}
