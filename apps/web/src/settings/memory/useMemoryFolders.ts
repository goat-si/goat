import * as Schema from "effect/Schema";
import { useLocalStorage } from "../../hooks/useLocalStorage";

const keys = Schema.Array(Schema.String);

export function useMemoryFolders(machine: string) {
  const [folders, save] = useLocalStorage(
    `goat2.memory.folders.v1.${machine}`,
    ["conflicts/"],
    keys,
  );
  const toggle = (key: string) =>
    save((previous) =>
      previous.includes(key) ? previous.filter((value) => value !== key) : [...previous, key],
    );
  return [new Set(folders), toggle] as const;
}
