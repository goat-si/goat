import { useLatestRef } from "../lib/useLatest";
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
import type { ScopedThreadRef } from "@goat2/contracts";
import { resolvePathLinkTarget } from "@goat2/client/file-links";
import { observeResize } from "../lib/observeResize";
import { EllipsisIcon, ListIcon, ListOrderedIcon, ListTodoIcon, MinusIcon, QuoteIcon, UndoIcon, RedoIcon } from "../components/solar";
import { Popover, PopoverPopup, PopoverTrigger } from "../components/ui/popover";
import { ScrollArea } from "../components/ui/scroll-area";
import type { DraftId } from "../composerDraftStore";
import { FileMarkdownSelectionToolbar } from "../components/files/FileMarkdownSelectionToolbar";
import ChatMarkdown from "../components/ChatMarkdown";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  markdownBodyToWysiwygHtml,
  splitMarkdownFrontmatter,
  wysiwygDocToMarkdown,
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

  const [appliedEnvelope, setAppliedEnvelope] = useState(() => splitMarkdownFrontmatter(contents));
  const appliedEnvelopeRef = useRef(appliedEnvelope);

  const lastEmittedRef = useRef<string>(contents);
  const onChangeRef = useLatestRef(onChange);
  const onSaveNowRef = useLatestRef(onSaveNow);
  const isDirtyRef = useLatestRef(isDirty);
  const composingRef = useRef(false);
  const pendingExternalContentsRef = useRef<string | null>(null);
  const deferredSyncTimerRef = useRef<number | null>(null);
  const deferredSyncAttemptsRef = useRef(0);
  const editorRef = useRef<ReturnType<typeof useEditor>>(null);
  const compositionBaselineDocRef = useRef<NonNullable<ReturnType<typeof useEditor>>["state"]["doc"] | null>(null);
  const lastCleanDocRef = useRef<NonNullable<ReturnType<typeof useEditor>>["state"]["doc"] | null>(null);

  const clearDeferredSyncTimer = () => {
    if (deferredSyncTimerRef.current !== null) {
      window.clearTimeout(deferredSyncTimerRef.current);
      deferredSyncTimerRef.current = null;
    }
    deferredSyncAttemptsRef.current = 0;
  };

  const applyExternalContents = (
    activeEditor: NonNullable<ReturnType<typeof useEditor>>,
    nextContents: string,
  ) => {
    lastEmittedRef.current = nextContents;
    const nextEnv = splitMarkdownFrontmatter(nextContents);
    appliedEnvelopeRef.current = nextEnv;
    setAppliedEnvelope(nextEnv);
    activeEditor.commands.setContent(markdownBodyToWysiwygHtml(nextEnv.body), { emitUpdate: false });
    lastCleanDocRef.current = activeEditor.state.doc;
    compositionBaselineDocRef.current = null;
  };

  const scheduleDeferredExternalSync = () => {
    if (pendingExternalContentsRef.current === null) return;
    if (deferredSyncTimerRef.current !== null) {
      window.clearTimeout(deferredSyncTimerRef.current);
      deferredSyncTimerRef.current = null;
    }
    const flush = () => {
      deferredSyncTimerRef.current = null;
      const activeEditor = editorRef.current;
      if (!activeEditor || activeEditor.isDestroyed) return;
      if (composingRef.current || activeEditor.view.composing) {
        if (deferredSyncAttemptsRef.current < 5) {
          deferredSyncAttemptsRef.current += 1;
          deferredSyncTimerRef.current = window.setTimeout(flush, 60);
        }
        return;
      }
      deferredSyncAttemptsRef.current = 0;
      const pending = pendingExternalContentsRef.current;
      pendingExternalContentsRef.current = null;
      const baselineDoc = compositionBaselineDocRef.current ?? lastCleanDocRef.current;
      compositionBaselineDocRef.current = null;
      if (pending === null || isDirtyRef.current || pending === lastEmittedRef.current) return;
      if (baselineDoc !== null && !activeEditor.state.doc.eq(baselineDoc)) {
        return;
      }
      applyExternalContents(activeEditor, pending);
    };
    deferredSyncTimerRef.current = window.setTimeout(flush, 60);
  };
  const lastSeparator = Math.max(relativePath.lastIndexOf("/"), relativePath.lastIndexOf("\\"));
  const imageBaseDir =
    lastSeparator >= 0
      ? resolvePathLinkTarget(relativePath.slice(0, lastSeparator + 1), cwd)
      : cwd;
  const rawBlockCtxRef = useLatestRef<RawBlockContext>({
    cwd,
    imageBaseDir,
    threadRef,
    workspaceMutationId,
    onSwitchToSource,
  });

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
    content: markdownBodyToWysiwygHtml(appliedEnvelope.body),
    editable: !readOnly,
    onCreate: ({ editor: created }) => {
      lastCleanDocRef.current = created.state.doc;
    },
    editorProps: {
      attributes: {
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": t("files.markdown.editorAria", { path: relativePath }),
        "data-file-markdown-wysiwyg-canvas": "",
        class: "goat2-md-wysiwyg-canvas",
      },
      handleKeyDown: (view, event) => {
        if (
          (event.metaKey || event.ctrlKey) &&
          (event.key.toLowerCase() === "s" || event.code === "KeyS")
        ) {
          event.preventDefault();
          if (!isImeComposingEvent(event) && !view.composing && !composingRef.current) {
            onSaveNowRef.current();
          }
          return true;
        }
        return false;
      },
      handleDOMEvents: {
        compositionstart: (view) => {
          composingRef.current = true;
          compositionBaselineDocRef.current = view.state.doc;
          clearDeferredSyncTimer();
          return false;
        },
        compositionend: () => {
          composingRef.current = false;
          scheduleDeferredExternalSync();
          return false;
        },
      },
    },
    onUpdate: ({ editor: activeEditor }) => {
      const nextMarkdown = wysiwygDocToMarkdown(activeEditor.getJSON(), appliedEnvelopeRef.current);
      if (nextMarkdown === lastEmittedRef.current) return;
      pendingExternalContentsRef.current = null;
      clearDeferredSyncTimer();
      lastEmittedRef.current = nextMarkdown;
      onChangeRef.current(nextMarkdown);
    },
    onDestroy: () => {
      composingRef.current = false;
      pendingExternalContentsRef.current = null;
      clearDeferredSyncTimer();
    },
  });

  // Sync external file updates (e.g. agent edits on disk) into TipTap when the user has no pending local edits.
  // ratchet-allow react-effect-hooks -- synchronizes external file revisions into the imperative TipTap editor instance
  useEffect(() => {
    editorRef.current = editor;
    if (!editor) return;
    if (editor.isEditable !== !readOnly) {
      editor.setEditable(!readOnly);
    }
    if (contents === lastEmittedRef.current || isDirty) {
      if (!isDirty && !editor.view.composing && !composingRef.current) {
        lastCleanDocRef.current = editor.state.doc;
      }
      pendingExternalContentsRef.current = null;
      clearDeferredSyncTimer();
      return;
    }
    if (editor.view.composing || composingRef.current) {
      pendingExternalContentsRef.current = contents;
      if (!composingRef.current) {
        scheduleDeferredExternalSync();
      }
      return;
    }
    pendingExternalContentsRef.current = null;
    clearDeferredSyncTimer();
    applyExternalContents(editor, contents);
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

  const [compactTools, setCompactTools] = useState(false);
  const measureTools = (node: HTMLDivElement | null) => {
    if (!node) return;
    return observeResize(node, ([entry]) => {
      if (entry) setCompactTools(entry.contentRect.width < 440);
    });
  };
  const keepFocus = (event: React.MouseEvent) => {
    event.preventDefault();
  };

  const extraTools = editor && toolbarState ? (
    <>
      <button
        type="button"
        className="goat2-md-toolbar-btn"
        aria-label={t("files.markdown.tool.bulletList")}
        aria-pressed={toolbarState.bulletList}
        onMouseDown={keepFocus}
        onClick={() => editor.chain().focus().toggleBulletList().run()}
      >
        <ListIcon aria-hidden className="size-3.5" />
      </button>
      <button
        type="button"
        className="goat2-md-toolbar-btn"
        aria-label={t("files.markdown.tool.orderedList")}
        aria-pressed={toolbarState.orderedList}
        onMouseDown={keepFocus}
        onClick={() => editor.chain().focus().toggleOrderedList().run()}
      >
        <ListOrderedIcon aria-hidden className="size-3.5" />
      </button>
      <button
        type="button"
        className="goat2-md-toolbar-btn"
        aria-label={t("files.markdown.tool.taskList")}
        aria-pressed={toolbarState.taskList}
        onMouseDown={keepFocus}
        onClick={() => editor.chain().focus().toggleTaskList().run()}
      >
        <ListTodoIcon aria-hidden className="size-3.5" />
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
        <QuoteIcon aria-hidden className="size-3.5" />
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
        <MinusIcon aria-hidden className="size-3.5" />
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
        <UndoIcon aria-hidden className="size-3.5" />
      </button>
      <button
        type="button"
        className="goat2-md-toolbar-btn"
        aria-label={t("files.markdown.tool.redo")}
        disabled={!toolbarState.canRedo}
        onMouseDown={keepFocus}
        onClick={() => editor.chain().focus().redo().run()}
      >
        <RedoIcon aria-hidden className="size-3.5" />
      </button>
    </>
  ) : null;

  return (
    <div className="goat2-md-wysiwyg-root" data-file-markdown-wysiwyg="">
      {!readOnly && editor && toolbarState ? (
        <div ref={measureTools} className="goat2-md-toolbar" role="toolbar" aria-label={t("files.markdown.toolbarAria")}>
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
          {compactTools ? (
            <Popover>
              <PopoverTrigger render={<button type="button" className="goat2-md-toolbar-btn" aria-label={t("sidebar.menu.more")} onMouseDown={keepFocus} />}>
                <EllipsisIcon aria-hidden className="size-3.5" />
              </PopoverTrigger>
              <PopoverPopup padding="none" align="end">
                <div className="goat2-md-toolbar-extra">{extraTools}</div>
              </PopoverPopup>
            </Popover>
          ) : extraTools}
        </div>
      ) : null}

      <ScrollArea className="min-h-0 flex-1">
        <div ref={setViewport} className="min-h-full">
          {appliedEnvelope.frontmatter ? (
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
                <pre className="goat2-md-frontmatter-pre">{appliedEnvelope.frontmatter.trim()}</pre>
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
