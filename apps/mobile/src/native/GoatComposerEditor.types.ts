import type { OrchestrationMessageContext, ServerProviderSkill } from "@goat2/contracts";
import type { Ref } from "react";
import type { StyleProp, TextStyle, ViewStyle } from "react-native";

import type { ComposerBotMentionTarget } from "../lib/composerBotMentions";
import type { ComposerEnterBehavior } from "../lib/composerEnterBehavior";

export type { ComposerEnterBehavior };

export type ComposerEditorSelection = {
  readonly start: number;
  readonly end: number;
};

export type ComposerTextPaste = {
  readonly value: string;
  readonly eventCount: number;
  readonly text: string;
  readonly selection: ComposerEditorSelection;
};

export interface ComposerEditorHandle {
  focus: () => void;
  blur: () => void;
  setSelection: (selection: ComposerEditorSelection) => void;
}

export interface ComposerEditorProps {
  readonly ref?: Ref<ComposerEditorHandle>;
  readonly value: string;
  readonly context?: OrchestrationMessageContext;
  /** The app icon file each `@Finder` chip shows, by context id. */
  readonly appChipIconUris?: ReadonlyMap<string, string>;
  /** Active bots whose `@handle` mentions render as bot avatar chips instead of file chips. */
  readonly botMentions?: ReadonlyArray<ComposerBotMentionTarget>;
  readonly clipboardFragment?: string;
  readonly onPasteContext?: (
    clipboard: ComposerTextPaste & {
      readonly fragment: string;
      readonly html: string;
    },
  ) => void;
  readonly skills?: ReadonlyArray<
    Pick<
      ServerProviderSkill,
      "name" | "displayName" | "shortDescription" | "description" | "enabled" | "userInvocable"
    > &
      Partial<Pick<ServerProviderSkill, "path">>
  >;
  readonly selection?: ComposerEditorSelection;
  /**
   * Bump when the parent replaces the text itself, as Send clearing the box does. While `value`
   * stays the replaced text, the editor applies it over native keystrokes it has not rendered yet
   * instead of treating it as a stale render.
   */
  readonly replaceRevision?: number;
  /**
   * With a new `replaceRevision`: the replacement keeps typing the native box appended after the
   * text it last reported (keystrokes made after Send, before the clear reached native). Set it
   * only for Send clearing the box; a replacement that hands the box to another owner (switching
   * bot, task or destination) must not carry the old owner's typing.
   */
  readonly replaceKeepsTyping?: boolean;
  readonly placeholder?: string;
  readonly autoFocus?: boolean;
  readonly editable?: boolean;
  /** Blocks user edits while preserving focus, selection, and the software keyboard. */
  readonly readOnly?: boolean;
  readonly scrollEnabled?: boolean;
  readonly autoCorrect?: boolean;
  readonly spellCheck?: boolean;
  readonly multiline?: boolean;
  readonly contentInsetVertical?: number;
  /** Android: center a single line vertically (collapsed pill); no-op on iOS. */
  readonly singleLineCentered?: boolean;
  readonly style?: StyleProp<ViewStyle>;
  readonly textStyle?: StyleProp<TextStyle>;
  readonly onChangeText: (value: string) => void;
  readonly onSelectionChange?: (selection: ComposerEditorSelection) => void;
  readonly onPasteImages?: (uris: ReadonlyArray<string>) => void;
  readonly onContextPress?: (reference: {
    readonly source: string;
    readonly start: number;
    readonly end: number;
  }) => void;
  readonly onPasteText?: (paste: ComposerTextPaste) => void;
  readonly onFocus?: () => void;
  readonly onBlur?: () => void;
  /**
   * Size of the laid-out text in dp, without insets. Width is the widest line, so a
   * one-line draft reports its natural width; only fires when the size changes.
   */
  readonly onContentSizeChange?: (size: {
    readonly width: number;
    readonly height: number;
  }) => void;
  /**
   * Hardware-keyboard Return behavior on iOS. No-op on Android, which has no
   * hardware Return handling.
   */
  readonly enterBehavior?: ComposerEnterBehavior;
  readonly submitTitle?: string;
  readonly alternateSubmitTitle?: string;
  /** Command chords set alternate to reverse follow-up behavior; Android always passes false. */
  readonly onSubmit?: (alternate: boolean) => void;
}
