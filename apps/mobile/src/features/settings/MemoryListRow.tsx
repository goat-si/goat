import { memo } from "react";
import { Pressable } from "react-native";
import type { MemoryItem } from "@goat2/contracts";
import { presentMemoryItem } from "@goat2/client-runtime/memory-presentation";
import { memoryPreview } from "@goat2/client/memory-browsing";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { MemoryProvenanceBadge } from "./MemoryErgonomics";
import { Copy } from "./memoryScreenParts";

/** One memory in the Memory list; it opens the memory's details. */
export const MemoryListRow = memo(function MemoryListRow(props: {
  readonly item: MemoryItem;
  readonly onPress: (item: MemoryItem) => void;
}) {
  const gt = useSafeGT();
  const { item, onPress } = props;
  const preview =
    item.status === "active"
      ? memoryPreview(item.payload.text)
      : item.status === "forgotten"
        ? gt("Forgotten memory")
        : gt("Conflicting memory");
  const presented = presentMemoryItem(item);
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={gt("Open memory: {preview}", { preview })}
      onPress={() => onPress(item)}
      className="gap-1 border-b border-border p-4"
    >
      <Text className={item.status === "forgotten" ? "text-foreground-muted" : "text-foreground"}>
        {preview}
      </Text>
      {item.status === "forgotten" ? (
        <Copy>{gt("The memory body has been removed.")}</Copy>
      ) : null}
      <Text className="text-sm text-foreground-muted">
        {presented.label}
        {presented.syncLabel ? ` · ${presented.syncLabel}` : ""}
      </Text>
      <MemoryProvenanceBadge item={item} />
    </Pressable>
  );
});
