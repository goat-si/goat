import type { PullRequestChangeBreakdown } from "@goat2/contracts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../../i18n/index";
import "../../i18n/groups/prDetail";

const KIND_LABEL_KEYS = {
  code: "threadPr.tab.code",
  tests: "prDetail.kindTests",
  mocks: "prDetail.kindMocks",
  generated: "prDetail.kindGenerated",
  docs: "providers.action.docs",
} satisfies Record<keyof NonNullable<PullRequestChangeBreakdown>, WebTranslationKey>;

type DiffTotals = { additions: number; deletions: number };

export function ChangeBreakdownGrid({
  breakdown,
  total,
}: {
  breakdown: NonNullable<PullRequestChangeBreakdown>;
  total?: DiffTotals;
}) {
  const t = useWebT();
  return (
    <div className="grid grid-cols-[auto_auto_auto] justify-start gap-x-4 gap-y-1 py-0.5 font-mono tabular-nums">
      {(Object.keys(KIND_LABEL_KEYS) as Array<keyof typeof KIND_LABEL_KEYS>).map((kind) => {
        const { additions, deletions } = breakdown[kind];
        return additions === 0 && deletions === 0 ? null : (
          <BreakdownRow
            key={kind}
            label={t(KIND_LABEL_KEYS[kind])}
            additions={additions}
            deletions={deletions}
          />
        );
      })}
      {total ? (
        <>
          <div className="col-span-3 border-t border-border" />
          <BreakdownRow label={t("usage.tokens.totalColumn")} additions={total.additions} deletions={total.deletions} />
        </>
      ) : null}
    </div>
  );
}

function BreakdownRow({ label, additions, deletions }: DiffTotals & { label: string }) {
  const locale = useWebLocale();
  return (
    <>
      <span className="font-sans">{label}</span>
      <span className="text-right text-diff-addition-foreground">
        +{additions.toLocaleString(locale)}
      </span>
      <span className="text-right text-diff-deletion">-{deletions.toLocaleString(locale)}</span>
    </>
  );
}
