import { Pressable, ScrollView, View } from "react-native";
import { AppText } from "../../../components/ui/AppText";
import { IconButton } from "../../../components/ui/IconButton";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import { cn } from "../../../lib/cn";
import type { NoteEditorCommand } from "./note-editor-protocol";

function formatLabel(command: NoteEditorCommand, gt: SafeGTFn): string {
  switch (command) {
    case "bold":
      return gt("Bold");
    case "italic":
      return gt("Italic");
    case "heading":
      return gt("Heading");
    case "bullet":
      return gt("Bulleted list");
    case "task":
      return gt("Checklist");
    default:
      return command;
  }
}

const formats: ReadonlyArray<{
  readonly command: NoteEditorCommand;
  readonly glyph: string;
  readonly className?: string;
}> = [
  { command: "bold", glyph: "B", className: "font-goat-bold" },
  { command: "italic", glyph: "I", className: "italic" },
  { command: "heading", glyph: "H", className: "font-goat-bold" },
  { command: "bullet", glyph: "•" },
  { command: "task", glyph: "☐" },
];

/** Formatting row above the keyboard while the live editor has focus. */
export function NoteEditorToolbar(props: {
  readonly source: boolean;
  readonly disabled: boolean;
  readonly onCommand: (command: NoteEditorCommand) => void;
  /** Shown while there is something to save; the toolbar is the one control above the keyboard. */
  readonly save: {
    readonly label: string;
    readonly disabled: boolean;
    readonly onPress: () => void;
  } | null;
}) {
  const gt = useSafeGT();
  return (
    <View className="flex-row items-center border-t border-border bg-sheet">
      <ScrollView
        horizontal
        keyboardShouldPersistTaps="always"
        showsHorizontalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="items-center px-1"
      >
        {formats.map((format) => (
          <Pressable
            key={format.command}
            accessibilityRole="button"
            accessibilityLabel={formatLabel(format.command, gt)}
            accessibilityState={{ disabled: props.disabled }}
            disabled={props.disabled}
            onPress={() => props.onCommand(format.command)}
            className="size-12 items-center justify-center active:opacity-60"
          >
            <AppText
              className={cn(
                "text-lg",
                props.disabled ? "text-foreground-muted" : "text-foreground",
                format.className,
              )}
            >
              {format.glyph}
            </AppText>
          </Pressable>
        ))}
        <IconButton
          icon="arrow.uturn.backward"
          accessibilityLabel={gt("Undo")}
          disabled={props.disabled}
          onPress={() => props.onCommand("undo")}
        />
        <IconButton
          icon="arrow.uturn.forward"
          accessibilityLabel={gt("Redo")}
          disabled={props.disabled}
          onPress={() => props.onCommand("redo")}
        />
        <IconButton
          icon="chevron.left.forwardslash.chevron.right"
          accessibilityLabel={gt("Show markdown")}
          selected={props.source}
          onPress={() => props.onCommand("toggleSource")}
        />
      </ScrollView>
      {props.save ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={props.save.label}
          accessibilityState={{ disabled: props.save.disabled }}
          disabled={props.save.disabled}
          onPress={props.save.onPress}
          className={cn(
            "ml-1 rounded-full px-3 py-1.5 active:opacity-70",
            props.save.disabled ? "bg-subtle-strong" : "bg-primary",
          )}
        >
          <AppText
            className={cn(
              "text-sm font-goat-medium",
              props.save.disabled ? "text-foreground-muted" : "text-primary-foreground",
            )}
          >
            {props.save.label}
          </AppText>
        </Pressable>
      ) : null}
      <IconButton
        icon="chevron.down"
        accessibilityLabel={gt("Hide keyboard")}
        onPress={() => props.onCommand("blur")}
      />
    </View>
  );
}
