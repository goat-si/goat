import { useState } from "react";
import { TextInput, View } from "react-native";
import type { EnvironmentId, ProjectId } from "@goat2/contracts";
import { useProjects } from "../../state/entities";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { SettingsActionRow } from "./components/SettingsActionRow";

const PAGE_SIZE = 20;

/** Candidate rows are created only while open, with an explicit per-page bound. */
export function MemoryProjectPicker({
  environmentId,
  excludeProjectId,
  label,
  candidateLabel,
  disabled,
  onSelect,
}: {
  environmentId: EnvironmentId;
  excludeProjectId?: ProjectId;
  label: string;
  candidateLabel: string;
  disabled?: boolean;
  onSelect: (projectId: ProjectId) => void;
}) {
  const gt = useSafeGT();
  const projects = useProjects();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [page, setPage] = useState(0);
  if (!open)
    return (
      <SettingsActionRow
        icon="folder"
        label={label}
        disabled={disabled}
        onPress={() => {
          setQuery("");
          setPage(0);
          setOpen(true);
        }}
      />
    );
  const matches = projects.filter(
    (project) =>
      project.environmentId === environmentId &&
      project.id !== excludeProjectId &&
      project.title.toLowerCase().includes(query.trim().toLowerCase()),
  );
  const currentPage = Math.min(page, Math.max(0, Math.ceil(matches.length / PAGE_SIZE) - 1));
  return (
    <View>
      <Text className="p-3 text-sm text-foreground-muted">{label}</Text>
      <View className="p-3">
        <TextInput
          accessibilityLabel={gt("Search projects")}
          placeholder={gt("Search projects")}
          value={query}
          onChangeText={(value) => {
            setQuery(value);
            setPage(0);
          }}
          className="min-h-11 rounded-lg border border-border p-3 text-foreground"
        />
      </View>
      <Text className="p-3 text-sm text-foreground-muted">
        {matches.length
          ? gt("Page {current} of {total}", {
              current: currentPage + 1,
              total: Math.ceil(matches.length / PAGE_SIZE),
            })
          : gt("No matching projects")}
      </Text>
      {matches.slice(currentPage * PAGE_SIZE, (currentPage + 1) * PAGE_SIZE).map((project) => (
        <SettingsActionRow
          key={project.id}
          icon="folder"
          label={`${candidateLabel}${project.title}`}
          disabled={disabled}
          onPress={() => {
            setOpen(false);
            onSelect(project.id);
          }}
        />
      ))}
      <SettingsActionRow
        icon="chevron.left"
        label={gt("Previous projects")}
        disabled={currentPage === 0}
        onPress={() => setPage(currentPage - 1)}
      />
      <SettingsActionRow
        icon="chevron.right"
        label={gt("Next projects")}
        disabled={(currentPage + 1) * PAGE_SIZE >= matches.length}
        onPress={() => setPage(currentPage + 1)}
      />
      <SettingsActionRow
        icon="xmark"
        label={gt("Close project chooser")}
        onPress={() => setOpen(false)}
      />
    </View>
  );
}
