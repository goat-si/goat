import { useEffect, useRef, useState } from "react";
import { View } from "react-native";
import Pdf from "react-native-pdf-jsi";

import { FilePreviewLoading, FilePreviewNotice } from "../features/files/FilePreviewFeedback";
import { useSafeGT } from "../i18n/safeGT";
import { pdfInitialPage, pdfLinkUrl, preparePdfPreview } from "../lib/pdfPreview";
import { tryOpenExternalUrl } from "../lib/openExternalUrl";
import { ControlPill } from "./ui/ControlPill";

function NativePdfPreview(props: { readonly uri: string; readonly onRetry: () => void }) {
  const gt = useSafeGT();
  const [localUri, setLocalUri] = useState<string | null>(null);
  const [error, setError] = useState<{ readonly message: string | null } | null>(null);
  const cached = useRef<Awaited<ReturnType<typeof preparePdfPreview>>>(null);

  useEffect(() => {
    const controller = new AbortController();
    void preparePdfPreview(props.uri, controller.signal)
      .then((file) => {
        if (controller.signal.aborted) file?.dispose();
        else {
          cached.current = file;
          setLocalUri(file?.uri ?? null);
        }
      })
      .catch((cause: unknown) => {
        if (!controller.signal.aborted) {
          setError({ message: cause instanceof Error ? cause.message : null });
        }
      });
    return () => {
      controller.abort();
      cached.current?.dispose();
      cached.current = null;
    };
  }, [props.uri]);

  if (error) {
    return (
      <View className="flex-1 gap-4 bg-card">
        <FilePreviewNotice title={gt("Could not load PDF")}>
          {error.message ?? gt("The PDF could not be loaded.")}
        </FilePreviewNotice>
        <View className="items-center">
          <ControlPill label={gt("Try again")} variant="pill" onPress={props.onRetry} />
        </View>
      </View>
    );
  }
  if (localUri === null) return <FilePreviewLoading message={gt("Loading PDF…")} background="card" />;

  return (
    <Pdf
      source={{ uri: localUri }}
      initialPage={pdfInitialPage(props.uri) - 1}
      enableAnnotationRendering
      enableDoubleTapZoom
      onLinkPress={({ url: href }) => {
        const url = pdfLinkUrl(href, props.uri);
        if (url !== null) void tryOpenExternalUrl(url, "file-preview");
      }}
      onError={() => {
        cached.current?.dispose();
        cached.current = null;
        setError({
          message: gt("The PDF could not be rendered. It may be damaged or password protected."),
        });
      }}
      style={{ flex: 1, width: "100%" }}
    />
  );
}

export function PdfPreview(props: { readonly uri: string }) {
  const [attempt, setAttempt] = useState(0);
  return (
    <NativePdfPreview
      key={`${props.uri}:${attempt}`}
      uri={props.uri}
      onRetry={() => setAttempt((value) => value + 1)}
    />
  );
}
