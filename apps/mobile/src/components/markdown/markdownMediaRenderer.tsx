import type { MarkdownImageRenderer } from "../../native/SelectableMarkdownText";
import {
  createMarkdownMediaRendererWith,
  type MarkdownMediaComponents,
  type MarkdownMediaRendererOptions,
} from "./createMarkdownMediaRenderer";
import {
  ThreadMarkdownDirectImage,
  ThreadMarkdownImage,
  ThreadMarkdownImageUnavailable,
} from "./MarkdownImage";
import { ThreadMarkdownVideo } from "./MarkdownVideo";

const DEFAULT_MARKDOWN_MEDIA_COMPONENTS: MarkdownMediaComponents = {
  getImage: () => ThreadMarkdownImage,
  getDirectImage: () => ThreadMarkdownDirectImage,
  getUnavailable: () => ThreadMarkdownImageUnavailable,
  getVideo: () => ThreadMarkdownVideo,
};

export function createMarkdownMediaRenderer(
  options: Omit<MarkdownMediaRendererOptions, "components">,
): MarkdownImageRenderer {
  return createMarkdownMediaRendererWith({
    ...options,
    components: DEFAULT_MARKDOWN_MEDIA_COMPONENTS,
  });
}
