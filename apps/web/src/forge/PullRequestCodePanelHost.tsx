import { type ReactNode, useState } from "react";

/**
 * Keeps the PR Code tab mounted off-flow (never display:none) after its first visit so inner
 * scrollTop and diff state survive Summary/Timeline switches without eager-fetching on load.
 */
export function PullRequestCodePanelHost({
  scopeKey,
  active,
  canRender,
  visible,
  cwd,
  renderCode,
  children,
}: {
  readonly scopeKey: string;
  readonly active: boolean;
  readonly canRender: boolean;
  readonly visible: boolean;
  readonly cwd: string | null | undefined;
  readonly renderCode: (cwd: string) => ReactNode;
  readonly children: ReactNode;
}) {
  const [mountedScope, setMountedScope] = useState<string | null>(null);
  const ready = Boolean(canRender && cwd);
  if (active && ready && visible && mountedScope !== scopeKey) {
    setMountedScope(scopeKey);
  }
  const keepMounted = ready && (mountedScope === scopeKey || (active && visible));
  const showCode = active && keepMounted;

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      {keepMounted && cwd ? (
        <div
          data-pr-code-tab-panel={showCode ? "visible" : "hidden"}
          className={
            showCode
              ? "flex min-h-0 flex-1 flex-col"
              : "pointer-events-none invisible absolute inset-0 flex flex-col overflow-hidden"
          }
          aria-hidden={!showCode || undefined}
          inert={!showCode ? true : undefined}
        >
          {renderCode(cwd)}
        </div>
      ) : null}
      {!showCode ? children : null}
    </div>
  );
}
