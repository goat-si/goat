import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { expect, it } from "vitest";
import { withEnglishInCode } from "./testing/interfaceWords.ts";

it("reconstructs the original lifted minimap", () => {
  let source = withEnglishInCode("TimelineMinimap.tsx", readFileSync(fileURLToPath(new URL("../components/chat/TimelineMinimap.tsx", import.meta.url)), "utf8"));
  // Inline the stable callbacks again so the existing reconstruction checks their full bodies.
  source = source.replace('import { useStableCallback } from "~/hooks/useStableCallback";\n', "");
  for (const name of ["selectPrevious", "selectNext"]) {
    const start = `  const ${name} = useStableCallback(() => {\n`;
    const body = source.split(start)[1]!.split("  });\n")[0]!;
    const inline = body.trimEnd().split("\n").map((line) => "          " + line).join("\n");
    source = source.replace(start + body + "  });\n", "")
      .replace(`onClick={${name}}`, `onClick={() => {\n${inline}\n            }}`);
  }
  source = source.replace("\n\n\n  if (items.length < TIMELINE_MINIMAP_MIN_ITEMS)", "\n\n  if (items.length < TIMELINE_MINIMAP_MIN_ITEMS)");
  // #5525: the row keys ignore the Enter that confirms an IME composition.
  expect(source).toContain("import { isImeComposingEvent } from \"../../ui-state/ime.ts\";\n");
  source = source.replace("import { isImeComposingEvent } from \"../../ui-state/ime.ts\";\n", "");
  expect(source).toContain("              if (isImeComposingEvent(event)) return;\n");
  source = source.replace("              if (isImeComposingEvent(event)) return;\n", "");
  expect(source).toContain("              const position = readPosition();\n              const index = resolveIndex(position);\n              const item = index === null || position.atEnd ? null : items[index + 1];\n              if (item) onSelect(item);");
  source = source.replace("              const position = readPosition();\n              const index = resolveIndex(position);\n              const item = index === null || position.atEnd ? null : items[index + 1];\n              if (item) onSelect(item);", "              if (nextItem) onSelect(nextItem);");
  expect(source).toContain("            disabled={(availability & 2) === 0}");
  source = source.replace("            disabled={(availability & 2) === 0}", "            disabled={nextItem === null}");
  expect(source).toContain("onFocus={() => setActiveIndex((current) => current ?? resolveIndex() ?? 0)}");
  source = source.replace("onFocus={() => setActiveIndex((current) => current ?? resolveIndex() ?? 0)}", "onFocus={() => setActiveIndex((current) => current ?? resolvedCurrentIndex ?? 0)}");
  expect(source).toContain("              const index = resolveIndex();\n              const item = index === null ? null : items[index - 1];\n              if (item) onSelect(item);");
  source = source.replace("              const index = resolveIndex();\n              const item = index === null ? null : items[index - 1];\n              if (item) onSelect(item);", "              if (previousItem) onSelect(previousItem);");
  expect(source).toContain("            disabled={(availability & 1) === 0}");
  source = source.replace("            disabled={(availability & 1) === 0}", "            disabled={previousItem === null}");
  expect(source).toContain("  // A position belongs to the exact row data that produced it. Until replacement rows\n  // have been measured, neither button may navigate using the old row indices.\n  const readPosition = () => {\n    if (!positionSource) return { index: currentIndex, atEnd };\n    const position = positionSource.getSnapshot();\n    return position.data === positionData ? position : { index: null, atEnd: false };\n  };\n  const resolveIndex = (position = readPosition()) => {\n    const index = position.index;\n    return index !== null && index >= 0 && index < items.length ? index : null;\n  };\n  const readAvailability = () => {\n    const position = readPosition();\n    const index = resolveIndex(position);\n    if (index === null) return 0;\n    return (items[index - 1] ? 1 : 0) | (!position.atEnd && items[index + 1] ? 2 : 0);\n  };\n  // Index changes within the middle of the list do not alter either button.\n  const availability = useSyncExternalStore(\n    positionSource?.subscribe ?? noPositionSubscription,\n    readAvailability,\n    readAvailability,\n  );\n");
  source = source.replace("  // A position belongs to the exact row data that produced it. Until replacement rows\n  // have been measured, neither button may navigate using the old row indices.\n  const readPosition = () => {\n    if (!positionSource) return { index: currentIndex, atEnd };\n    const position = positionSource.getSnapshot();\n    return position.data === positionData ? position : { index: null, atEnd: false };\n  };\n  const resolveIndex = (position = readPosition()) => {\n    const index = position.index;\n    return index !== null && index >= 0 && index < items.length ? index : null;\n  };\n  const readAvailability = () => {\n    const position = readPosition();\n    const index = resolveIndex(position);\n    if (index === null) return 0;\n    return (items[index - 1] ? 1 : 0) | (!position.atEnd && items[index + 1] ? 2 : 0);\n  };\n  // Index changes within the middle of the list do not alter either button.\n  const availability = useSyncExternalStore(\n    positionSource?.subscribe ?? noPositionSubscription,\n    readAvailability,\n    readAvailability,\n  );\n", "  const resolvedCurrentIndex =\n    currentIndex !== null && currentIndex >= 0 && currentIndex < items.length ? currentIndex : null;\n  const previousItem =\n    resolvedCurrentIndex === null ? null : (items[resolvedCurrentIndex - 1] ?? null);\n  const nextItem =\n    resolvedCurrentIndex === null || atEnd ? null : (items[resolvedCurrentIndex + 1] ?? null);\n");
  expect(source).toContain("  atEnd: boolean;\n  positionSource?: MinimapPositionSource;\n  positionData?: unknown;\n  items:");
  source = source.replace("  atEnd: boolean;\n  positionSource?: MinimapPositionSource;\n  positionData?: unknown;\n  items:", "  atEnd: boolean;\n  items:");
  expect(source).toContain("  currentIndex,\n  atEnd,\n  positionSource,\n  positionData,\n  items,");
  source = source.replace("  currentIndex,\n  atEnd,\n  positionSource,\n  positionData,\n  items,", "  currentIndex,\n  atEnd,\n  items,");
  expect(source).toContain("export interface MinimapPositionSource {\n  subscribe: (listener: () => void) => () => void;\n  getSnapshot: () => { data: unknown; index: number | null; atEnd: boolean };\n}\nconst noPositionSubscription = () => () => {};\n\nexport function TimelineMinimap({");
  source = source.replace("export interface MinimapPositionSource {\n  subscribe: (listener: () => void) => () => void;\n  getSnapshot: () => { data: unknown; index: number | null; atEnd: boolean };\n}\nconst noPositionSubscription = () => () => {};\n\nexport function TimelineMinimap({", "export function TimelineMinimap({");
  expect(source).toContain("import { useEffect, useRef, useState, useSyncExternalStore, type MouseEvent } from \"react\";");
  source = source.replace("import { useEffect, useRef, useState, useSyncExternalStore, type MouseEvent } from \"react\";", "import { useEffect, useRef, useState, type MouseEvent } from \"react\";");
  expect(createHash("sha256").update(source).digest("hex")).toBe("5cc0b6ef6726ffe8bb4457524bb846f5ce6071b583724d752087004f307b7692");
});
