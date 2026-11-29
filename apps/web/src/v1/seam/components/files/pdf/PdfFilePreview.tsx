// Seam (P3-R): replaces v1 apps/web/src/components/files/pdf/PdfFilePreview.tsx @916b5ccc1b2 for the lifted
// BrowserDocumentFrame (html-render rows never take its PDF branch). The PDF viewer is P3-F's (Files tab); until it lifts
// v1's, a PDF document says so.
export default function PdfFilePreview(props: { readonly title: string } & Record<string, unknown>) {
  return <p className="flex flex-1 items-center justify-center text-muted-foreground text-xs">{props.title}: PDF preview is not available here yet.</p>;
}
