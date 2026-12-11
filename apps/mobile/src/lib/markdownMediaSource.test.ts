import { ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";
import { resolveMobileMarkdownMediaSource } from "./markdownMediaSource";

describe("mobile Markdown draft media", () => {
  it("authorizes relative images and videos against the draft directory", () => {
    for (const name of ["diagram.svg", "clip.mp4"]) {
      expect(
        resolveMobileMarkdownMediaSource(`./${name}`, {
          threadId: undefined,
          workspaceRoot: "/project/docs",
          imageEmbed: true,
        }),
      ).toMatchObject({
        access: "environment",
        resource: {
          _tag: "draft-workspace-file",
          cwd: "/project/docs",
          path: `/project/docs/${name}`,
        },
      });
    }
  });

  it("keeps thread authorization when a thread exists", () => {
    const threadId = ThreadId.make("markdown-thread");
    expect(
      resolveMobileMarkdownMediaSource("image.png", { threadId, workspaceRoot: "/project" }),
    ).toMatchObject({ resource: { _tag: "media-file", threadId, path: "/project/image.png" } });
  });

  it("keeps direct URLs direct and rejects unresolvable or blocked references", () => {
    const input = { threadId: undefined, workspaceRoot: "/project" };
    expect(resolveMobileMarkdownMediaSource("https://example.com/image.png", input)).toMatchObject({
      access: "direct",
      uri: "https://example.com/image.png",
    });
    expect(resolveMobileMarkdownMediaSource("javascript:alert(1)", input)).toBeNull();
    expect(resolveMobileMarkdownMediaSource("image.png", { threadId: undefined })).toBeNull();
  });

  it("expands home paths and strips hostOnly on absolute media resolved from external docs", () => {
    const threadId = ThreadId.make("markdown-thread");
    const homeMedia = resolveMobileMarkdownMediaSource("~/Developer/iosforge/shot.png", {
      threadId,
      workspaceRoot: "/Users/alex/repo",
    });
    expect(homeMedia).toMatchObject({
      access: "environment",
      resource: {
        _tag: "media-file",
        threadId,
        path: "/Users/alex/Developer/iosforge/shot.png",
      },
    });

    const externalDocRelative = resolveMobileMarkdownMediaSource("shot.png", {
      threadId,
      workspaceRoot: "/Users/alex/.gestalt",
    });
    expect(externalDocRelative).toMatchObject({
      access: "environment",
      resource: {
        _tag: "media-file",
        threadId,
        path: "/Users/alex/.gestalt/shot.png",
      },
    });
    if (
      externalDocRelative?.access === "environment" &&
      externalDocRelative.resource._tag === "media-file"
    ) {
      expect("hostOnly" in externalDocRelative.resource).toBe(false);
    }
  });
});
