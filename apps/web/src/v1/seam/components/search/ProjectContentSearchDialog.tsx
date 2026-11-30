// Seam (G20) for v1 apps/web/src/components/search/ProjectContentSearchDialog.tsx @916b5ccc1b2:
// Workspace content search (Cmd+Shift+F) is planned for a later P3-F slice; renders an honest empty state.
export function ProjectContentSearchDialog(_props: { readonly onOpenChange: (open: boolean) => void }) {
  return (
    <div className="px-4 py-6 text-center text-sm text-muted-foreground">
      Workspace content search is not available yet.
    </div>
  );
}
