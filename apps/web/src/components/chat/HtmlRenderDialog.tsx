import type { ScopedThreadRef } from "@goat2/contracts";
import type { HtmlRenderReference } from "@goat2/client/html-render";
import { useState } from "react";
import { useWebT } from "~/i18n/index.ts";
import { HtmlRenderDocument } from "../files/BrowserDocumentFrame";
import { SaveAsArtifactButton } from "./SaveAsArtifactButton";
import { VisualDialogLayout } from "~/VisualDialogLayout";

async function fetchHtmlRenderPage(src: string): Promise<string> {
  if (!src) throw new Error("The page is not available.");
  const response = await fetch(src, { credentials: "omit", cache: "no-store" });
  if (!response.ok) throw new Error("The page could not be read.");
  return response.text();
}

export function HtmlRenderDialog(props: {
  readonly src: string;
  readonly htmlRender: HtmlRenderReference;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const [contentHeight, setContentHeight] = useState<number>();
  return (
    <VisualDialogLayout
      htmlRender={props.htmlRender}
      dialogTitle={t("chat.visualExpandedTitle", { title: props.htmlRender.title })}
      contentHeight={contentHeight}
      onClose={props.onClose}
      actions={
        <SaveAsArtifactButton
          threadRef={props.threadRef}
          sourceKey={props.htmlRender.attachmentId}
          title={props.htmlRender.title}
          size="icon-sm"
          load={() => fetchHtmlRenderPage(props.src)}
        />
      }
    >
      <HtmlRenderDocument
        src={props.src}
        title={props.htmlRender.title}
        threadRef={props.threadRef}
        className="block size-full"
        onContentHeight={setContentHeight}
      />
    </VisualDialogLayout>
  );
}
