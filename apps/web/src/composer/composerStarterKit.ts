// The composer's base TipTap extensions: @tiptap/starter-kit without what the composer turns off (link with its URL
// scanner, underline, the drop and gap cursors, the trailing node), so the first frame does not parse them (#7115). Order
// and options are the kit's; composerStarterKit.test.ts compares the resulting editors. Settings > Memory uses the kit.
import type { AnyExtension } from "@tiptap/core";
import { Blockquote } from "@tiptap/extension-blockquote";
import { Bold } from "@tiptap/extension-bold";
import { Code } from "@tiptap/extension-code";
import { CodeBlock } from "@tiptap/extension-code-block";
import { Document } from "@tiptap/extension-document";
import { HardBreak } from "@tiptap/extension-hard-break";
import { Heading } from "@tiptap/extension-heading";
import { HorizontalRule } from "@tiptap/extension-horizontal-rule";
import { Italic } from "@tiptap/extension-italic";
import { BulletList, ListItem, ListKeymap, OrderedList } from "@tiptap/extension-list";
import { Paragraph } from "@tiptap/extension-paragraph";
import { Strike } from "@tiptap/extension-strike";
import { Text } from "@tiptap/extension-text";
import { UndoRedo } from "@tiptap/extensions";

/** Plain text keeps paragraphs, line breaks, undo and the list keymap; rich text adds the marks and blocks. */
export function composerStarterKit(richText: boolean): AnyExtension[] {
  return richText
    ? [Bold, Blockquote, BulletList, Code, CodeBlock, Document, HardBreak, Heading, UndoRedo, HorizontalRule, Italic, ListItem, ListKeymap, OrderedList, Paragraph, Strike, Text]
    : [Document, HardBreak, UndoRedo, ListKeymap, Paragraph, Text];
}
