// The thread's project scripts as a thread header shows them, for the tests that render them on their own
// (terminal/projectScripts.browser.test.tsx, remote/RemoteSurfaceNotice.test.tsx): the control in its v1 boundary and
// atom registry, which the details card provides in the app (terminal/ThreadProjectScriptsControl.tsx).
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { ThreadProjectScriptsControl } from "../terminal/ThreadProjectScriptsControl";
import { V1Boundary } from "../V1Boundary";

export function ProjectScripts({ threadId, cwd }: { readonly threadId: string; readonly cwd: string }) {
  return (
    <V1Boundary data-project-scripts="" style={{ display: "contents" }}>
      <AppAtomRegistryProvider>
        <ThreadProjectScriptsControl threadId={threadId} cwd={cwd} displayMode="toolbar" />
      </AppAtomRegistryProvider>
    </V1Boundary>
  );
}
