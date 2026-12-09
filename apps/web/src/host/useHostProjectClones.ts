import { useEffect, useState } from "react";
import { useClient } from "./HostProvider.tsx";
import type { ProjectClonesFeed } from "@goat2/client";

const EMPTY: ProjectClonesFeed = { clones: [], unavailable: null };

export function useHostProjectClones(): ProjectClonesFeed {
  const client = useClient();
  const [feed, setFeed] = useState<ProjectClonesFeed>(EMPTY);
  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to host project_clones feed
  useEffect(() => client.watchProjectClones(setFeed), [client]);
  return feed;
}
