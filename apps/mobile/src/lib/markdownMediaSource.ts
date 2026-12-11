import {
  classifyMarkdownImageSource,
  expandHomeWithCwd,
  isAbsoluteMediaPath,
  isHomeRelativePath,
} from "@goat2/client";
import {
  resolveMediaSource,
  type ResolveMediaSourceInput,
} from "@goat2/client-runtime/media-source";

function normalizeResolvedMediaSource(media: ReturnType<typeof resolveMediaSource>) {
  if (
    media?.access === "environment" &&
    media.resource._tag === "media-file" &&
    media.resource.hostOnly &&
    isAbsoluteMediaPath(media.resource.path)
  ) {
    return {
      ...media,
      resource: {
        _tag: "media-file" as const,
        threadId: media.resource.threadId,
        path: media.resource.path,
      },
    };
  }
  return media;
}

export function resolveMobileMarkdownMediaSource(href: string, input: ResolveMediaSourceInput) {
  const effectiveHref = isHomeRelativePath(href)
    ? expandHomeWithCwd(href, input.workspaceRoot)
    : href;
  const media = normalizeResolvedMediaSource(resolveMediaSource(effectiveHref, input));
  if (media?.access !== "unavailable" || !input.workspaceRoot) return media;
  const source = classifyMarkdownImageSource(effectiveHref, input.workspaceRoot);
  if (source._tag !== "WorkspaceFile") return media;
  return {
    ...media,
    access: "environment" as const,
    resource: {
      _tag: "draft-workspace-file" as const,
      cwd: input.workspaceRoot,
      path: source.path,
    },
  };
}
