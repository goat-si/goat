// The host's projects (subscribe_projects, lane C C5-2c; served by lane P5-P's projects module). Until the module lands
// the host refuses the subscription: the feed is empty and says why (unavailable).
import { useEffect, useState } from "react";
import { useClient } from "./HostProvider.tsx";
import type { ProjectsFeed } from "./client.ts";

const EMPTY: ProjectsFeed = { projects: [], unavailable: null };

export function useHostProjects(): ProjectsFeed {
  const client = useClient();
  const [feed, setFeed] = useState<ProjectsFeed>(EMPTY);
  useEffect(() => client.watchProjects(setFeed), [client]);
  return feed;
}
