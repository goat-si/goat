import { useSelectWorkspaceDetail } from "../workspace/useSelectWorkspaceDetail";
import { useAtomValue } from "@effect/atom-react";
import { connectionRoutes } from "@goat2/client-runtime/connection";
import type { EnvironmentId, NoteThreadLink } from "@goat2/contracts";
import * as Option from "effect/Option";
import { View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { environmentCatalog } from "../../connection/catalog";
import { useThreadShell } from "../../state/entities";
import { Button } from "../../components/ui/Button";
import { useSafeGT } from "../../i18n/safeGT";
import { noteThreadPresentation } from "./notes-model";

export function NoteLinkedThread({
  environmentId,
  link,
}: {
  readonly environmentId: EnvironmentId;
  readonly link: NoteThreadLink;
}) {
  const gt = useSafeGT();
  const selectDetail = useSelectWorkspaceDetail();
  const catalog = useAtomValue(environmentCatalog.catalogValueAtom);
  const destination =
    link.host === null
      ? environmentId
      : [...catalog.entries].find(
          ([, entry]) =>
            entry.target.label === link.host ||
            connectionRoutes(entry).some((route) => {
              const profile = Option.getOrNull(route.profile);
              return profile?._tag === "SshConnectionProfile" && profile.target.alias === link.host;
            }),
        )?.[0];
  const shell = useThreadShell(
    destination ? { environmentId: destination, threadId: link.threadId } : null,
  );
  const presentation = noteThreadPresentation(link, shell?.title, gt);
  return (
    <View className="gap-2 rounded-xl border border-border bg-card p-4">
      <Text className="font-goat-bold text-foreground">{presentation.label}</Text>
      <Text className="text-sm text-foreground-muted">{presentation.status}</Text>
      {link.lastResult?.summary ? (
        <Text className="text-foreground">{link.lastResult.summary}</Text>
      ) : null}
      {destination ? (
        <Button
          fullWidth
          label={gt("Open thread")}
          tone="secondary"
          onPress={() =>
            selectDetail({
              name: "Thread",
              params: { environmentId: destination, threadId: link.threadId },
            })
          }
        />
      ) : null}
    </View>
  );
}
