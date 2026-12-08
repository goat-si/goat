// GOAT Artifacts P1-D: the Diff tab, one version against an older one, line by line (lineDiff.ts). Gutters carry the
// old and new line numbers and a +/- sign, so the change never depends on color alone.
import { useWebT } from "../i18n/index.ts";
import { diffLines } from "./lineDiff.ts";

export function ArtifactDiffView(props: { readonly oldText: string; readonly newText: string; readonly oldVersion: number; readonly newVersion: number }) {
  const webT = useWebT();
  const diff = diffLines(props.oldText, props.newText);
  if (diff.tooLarge) {
    return <div className="artifact-viewer-empty" role="status">{webT("artifacts.diff.tooLarge")}</div>;
  }
  return (
    <div className="artifact-viewer-scroll" data-artifact-diff="">
      <div className="artifact-diff-summary" data-artifact-diff-summary="">
        {webT("artifacts.diff.summary", { from: props.oldVersion, to: props.newVersion, added: diff.added, removed: diff.removed })}
      </div>
      {diff.added === 0 && diff.removed === 0 ? (
        <div className="artifact-viewer-empty" role="status">{webT("artifacts.diff.same")}</div>
      ) : (
        <table className="artifact-diff">
          <tbody>
            {diff.lines.map((line, index) => (
              <tr key={index} data-diff={line.kind}>
                <td className="artifact-diff-num">{line.kind === "added" ? "" : line.oldLine}</td>
                <td className="artifact-diff-num">{line.kind === "removed" ? "" : line.newLine}</td>
                <td className="artifact-diff-sign" aria-hidden="true">{line.kind === "added" ? "+" : line.kind === "removed" ? "-" : " "}</td>
                <td className="artifact-diff-text">{line.text}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}
