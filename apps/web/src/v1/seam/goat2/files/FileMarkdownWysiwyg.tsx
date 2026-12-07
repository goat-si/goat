// Live WYSIWYG Markdown editor for the Right Panel Files surface powered by @tiptap/react + @tiptap/starter-kit.
// Default editing experience for writable .md files: edits headings, prose, marks, links, lists, checklists,
// quotes, and code blocks live while preserving YAML frontmatter, GFM tables, Mermaid diagrams, GitHub Alerts,
// block math, raw HTML, and inline images byte-for-byte verbatim.
import { useEffect, useRef, useState } from "react";
import {
  EditorContent,
  NodeViewWrapper,
  ReactNodeViewRenderer,
  useEditor,
  useEditorState,
  type NodeViewProps,
} from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import type { ScopedThreadRef } from "@goat/contracts";
import { resolvePathLinkTarget } from "@goat/shared/fileLinks";
import { ScrollArea } from "../../../components/ui/scroll-area";
import type { DraftId } from "../../../composerDraftStore";
import { FileMarkdownSelectionToolbar } from "../../../components/files/FileMarkdownSelectionToolbar";
import ChatMarkdown from "../../../components/ChatMarkdown";
import { useWebT } from "../../../../i18n/index.ts";
import {
  markdownBodyToWysiwygHtml,
  splitMarkdownFrontmatter,
  wysiwygDocToMarkdown,
  type MarkdownEnvelope,
  type RawMarkdownBlockKind,
} from "./markdownWysiwygCodec";
import {
  RawInlineMarkdownExtension,
  RawMarkdownBlockExtension,
  TaskItemExtension,
  TaskListExtension,
} from "./markdownWysiwygExtensions";
import "./fileMarkdownWysiwyg.css";

interface RawBlockContext {
  readonly cwd: string;
  readonly imageBaseDir: string;
  readonly threadRef: ScopedThreadRef;
  readonly workspaceMutationId: string | null;
  readonly onSwitchToSource: (() => void) | undefined;
}

function RawMarkdownBlockView(props: NodeViewProps & { readonly ctxRef: { current: RawBlockContext } }) {
  const t = useWebT();
  const raw = typeof props.node.attrs.raw === "string" ? props.node.attrs.raw : "";
  const kind = (props.node.attrs.kind as RawMarkdownBlockKind) || "raw";
  const ctx = props.ctxRef.current;

  const kindLabel =
    kind === "table"
      ? t("files.markdown.block.table")
      : kind === "mermaid"
        ? t("files.markdown.block.mermaid")
        : kind === "callout"
          ? t("files.markdown.block.callout")
          : kind === "math"
            ? t("files.markdown.block.math")
            : kind === "html"
              ? t("files.markdown.block.html")
              : t("files.markdown.block.raw");

  return (
    <NodeViewWrapper className="goat2-md-raw-block-shell" contentEditable={false} data-raw-block-kind={kind}>
      <div className="goat2-md-raw-block-bar">
        <span>{kindLabel}</span>
        {ctx.onSwitchToSource ? (
          <button
            type="button"
            className="goat2-md-raw-block-edit-btn"
            onClick={ctx.onSwitchToSource}
          >
            {t("files.markdown.editInSource")}
          </button>
        ) : null}
      </div>
      <div className="goat2-md-raw-block-body">
        {kind === "html" || kind === "raw" ? (
          <pre className="m-0 overflow-x-auto font-mono text-xs text-muted-foreground">{raw}</pre>
        ) : (
          <ChatMarkdown
            text={raw}
            cwd={ctx.cwd}
            imageBaseDir={ctx.imageBaseDir}
            threadRef={ctx.threadRef}
            workspaceMutationId={ctx.workspaceMutationId}
          />
        )}
      </div>
    </NodeViewWrapper>
  );
}

export interface FileMarkdownWysiwygProps {
  readonly contents: string;
  readonly cwd: string;
  readonly relativePath: string;
  readonly threadRef: ScopedThreadRef;
  readonly composerDraftTarget: ScopedThreadRef | DraftId;
  readonly workspaceMutationId: string | null;
  readonly readOnly: boolean;
  readonly isDirty: boolean;
  readonly onChange: (nextContents: string) => void;
  readonly onSaveNow: () => void;
  readonly onSwitchToSource?: () => void;
}

export function FileMarkdownWysiwyg({
  contents,
  cwd,
  relativePath,
  threadRef,
  composerDraftTarget,
  workspaceMutationId,
  readOnly,
  isDirty,
  onChange,
  onSaveNow,
  onSwitchToSource,
}: FileMarkdownWysiwygProps) {
  const t = useWebT();
  const [viewport, setViewport] = useState<HTMLElement | null>(null);
  const [frontmatterOpen, setFrontmatterOpen] = useState(false);

  const envelope = splitMarkdownFrontmatter(contents);
  const envelopeRef = useRef<MarkdownEnvelope>(envelope);
  envelopeRef.current = envelope;

  const lastEmittedRef = useRef<string>(contents);
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const onSaveNowRef = useRef(onSaveNow);
  onSaveNowRef.current = onSaveNow;
  const lastSeparator = Math.max(relativePath.lastIndexOf("/"), relativePath.lastIndexOf("\\"));
  const imageBaseDir =
    lastSeparator >= 0
      ? resolvePathLinkTarget(relativePath.slice(0, lastSeparator + 1), cwd)
      : cwd;
  const rawBlockCtxRef = useRef<RawBlockContext>({
    cwd,
    imageBaseDir,
    threadRef,
    workspaceMutationId,
    onSwitchToSource,
  });
  rawBlockCtxRef.current = { cwd, imageBaseDir, threadRef, workspaceMutationId, onSwitchToSource };

  const [rawBlockExtension] = useState(() =>
    RawMarkdownBlockExtension.extend({
      addNodeView() {
        return ReactNodeViewRenderer((nodeProps: NodeViewProps) => (
          <RawMarkdownBlockView {...nodeProps} ctxRef={rawBlockCtxRef} />
        ));
      },
    }),
  );

  const editor = useEditor({
    extensions: [
      StarterKit.configure({
        link: { openOnClick: false },
      }),
      TaskListExtension,
      TaskItemExtension,
      rawBlockExtension,
      RawInlineMarkdownExtension,
    ],
    content: markdownBodyToWysiwygHtml(envelope.body),
    editable: !readOnly,
    editorProps: {
      attributes: {
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": t("files.markdown.editorAria", { path: relativePath }),
        "data-file-markdown-wysiwyg-canvas": "",
        class: "goat2-md-wysiwyg-canvas",
      },
      handleKeyDown: (_view, event) => {
        if (
          (event.metaKey || event.ctrlKey) &&
          (event.key.toLowerCase() === "s" || event.code === "KeyS")
        ) {
          event.preventDefault();
          if (!event.isComposing) {
            onSaveNowRef.current();
          }
          return true;
        }
        return false;
      },
    },
    onUpdate: ({ editor: activeEditor }) => {
      const nextMarkdown = wysiwygDocToMarkdown(activeEditor.getJSON(), envelopeRef.current);
      if (nextMarkdown === lastEmittedRef.current) return;
      lastEmittedRef.current = nextMarkdown;
      onChangeRef.current(nextMarkdown);
    },
  });

  // Sync external file updates (e.g. agent edits on disk) into TipTap when the user has no pending local edits.
  // ratchet-allow react-effect-hooks -- synchronizes external file revisions into the imperative TipTap editor instance
  useEffect(() => {
    if (!editor) return;
    if (editor.isEditable !== !readOnly) {
      editor.setEditable(!readOnly);
    }
    if (contents === lastEmittedRef.current || isDirty) return;
    lastEmittedRef.current = contents;
    const nextEnv = splitMarkdownFrontmatter(contents);
    envelopeRef.current = nextEnv;
    editor.commands.setContent(markdownBodyToWysiwygHtml(nextEnv.body), { emitUpdate: false });
  }, [contents, editor, isDirty, readOnly]);

  const toolbarState = useEditorState({
    editor,
    selector: ({ editor: active }) => {
      if (!active) {
        return {
          h1: false,
          h2: false,
          h3: false,
          bold: false,
          italic: false,
          strike: false,
          code: false,
          bulletList: false,
          orderedList: false,
          taskList: false,
          blockquote: false,
          codeBlock: false,
          canUndo: false,
          canRedo: false,
        };
      }
      return {
        h1: active.isActive("heading", { level: 1 }),
        h2: active.isActive("heading", { level: 2 }),
        h3: active.isActive("heading", { level: 3 }),
        bold: active.isActive("bold"),
        italic: active.isActive("italic"),
        strike: active.isActive("strike"),
        code: active.isActive("code"),
        bulletList: active.isActive("bulletList"),
        orderedList: active.isActive("orderedList"),
        taskList: active.isActive("taskList"),
        blockquote: active.isActive("blockquote"),
        codeBlock: active.isActive("codeBlock"),
        canUndo: active.can().undo(),
        canRedo: active.can().redo(),
      };
    },
  });

  const keepFocus = (event: React.MouseEvent) => {
    event.preventDefault();
  };

  return (
    <div className="goat2-md-wysiwyg-root" data-file-markdown-wysiwyg="">
      {!readOnly && editor && toolbarState ? (
        <div className="goat2-md-toolbar" role="toolbar" aria-label={t("files.markdown.toolbarAria")}>
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.h1")}
            aria-pressed={toolbarState.h1}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleHeading({ level: 1 }).run()}
          >
            H1
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.h2")}
            aria-pressed={toolbarState.h2}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleHeading({ level: 2 }).run()}
          >
            H2
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.h3")}
            aria-pressed={toolbarState.h3}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleHeading({ level: 3 }).run()}
          >
            H3
          </button>
          <span className="goat2-md-toolbar-sep" aria-hidden="true" />
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.bold")}
            aria-pressed={toolbarState.bold}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleBold().run()}
          >
            B
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn italic"
            aria-label={t("files.markdown.tool.italic")}
            aria-pressed={toolbarState.italic}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleItalic().run()}
          >
            I
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn line-through"
            aria-label={t("files.markdown.tool.strike")}
            aria-pressed={toolbarState.strike}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleStrike().run()}
          >
            S
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn font-mono"
            aria-label={t("files.markdown.tool.code")}
            aria-pressed={toolbarState.code}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleCode().run()}
          >
            {"</>"}
          </button>
          <span className="goat2-md-toolbar-sep" aria-hidden="true" />
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.bulletList")}
            aria-pressed={toolbarState.bulletList}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleBulletList().run()}
          >
            •
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.orderedList")}
            aria-pressed={toolbarState.orderedList}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleOrderedList().run()}
          >
            1.
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.taskList")}
            aria-pressed={toolbarState.taskList}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleTaskList().run()}
          >
            ☑
          </button>
          <span className="goat2-md-toolbar-sep" aria-hidden="true" />
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.quote")}
            aria-pressed={toolbarState.blockquote}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleBlockquote().run()}
          >
            “
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn font-mono"
            aria-label={t("files.markdown.tool.codeBlock")}
            aria-pressed={toolbarState.codeBlock}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().toggleCodeBlock().run()}
          >
            {"{}"}
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.divider")}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().setHorizontalRule().run()}
          >
            —
          </button>
          <span className="goat2-md-toolbar-sep" aria-hidden="true" />
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.undo")}
            disabled={!toolbarState.canUndo}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().undo().run()}
          >
            ↶
          </button>
          <button
            type="button"
            className="goat2-md-toolbar-btn"
            aria-label={t("files.markdown.tool.redo")}
            disabled={!toolbarState.canRedo}
            onMouseDown={keepFocus}
            onClick={() => editor.chain().focus().redo().run()}
          >
            ↷
          </button>
        </div>
      ) : null}

      <ScrollArea className="min-h-0 flex-1">
        <div ref={setViewport} className="min-h-full">
          {envelope.frontmatter ? (
            <div className="goat2-md-frontmatter" data-file-markdown-frontmatter="">
              <div className="goat2-md-frontmatter-header">
                <button
                  type="button"
                  className="goat2-md-frontmatter-toggle"
                  aria-expanded={frontmatterOpen}
                  onClick={() => setFrontmatterOpen((v) => !v)}
                >
                  <span>{frontmatterOpen ? "▾" : "▸"}</span>
                  <span>{t("files.markdown.frontmatter")}</span>
                </button>
                {onSwitchToSource ? (
                  <button
                    type="button"
                    className="goat2-md-raw-block-edit-btn"
                    onClick={onSwitchToSource}
                  >
                    {t("files.markdown.editInSource")}
                  </button>
                ) : null}
              </div>
              {frontmatterOpen ? (
                <pre className="goat2-md-frontmatter-pre">{envelope.frontmatter.trim()}</pre>
              ) : null}
            </div>
          ) : null}
          <EditorContent editor={editor} />
          <FileMarkdownSelectionToolbar
            viewport={viewport}
            cwd={cwd}
            relativePath={relativePath}
            composerDraftTarget={composerDraftTarget}
          />
        </div>
      </ScrollArea>
    </div>
  );
}
