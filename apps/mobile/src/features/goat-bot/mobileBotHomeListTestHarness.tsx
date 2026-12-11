import { useImperativeHandle, type ReactNode, type Ref } from "react";

type HomeEntry = { readonly key: string };
type ScrollParams = {
  readonly index: number;
  readonly viewPosition: number;
  readonly viewOffset: number;
  readonly animated?: boolean;
};
type HomeListProps = {
  readonly data: ReadonlyArray<HomeEntry>;
  readonly renderItem: (info: { item: HomeEntry; index: number }) => ReactNode;
  readonly ref?: Ref<unknown>;
} & Record<string, unknown>;

/** What a test sees of Home's list; every hook is read when the list renders, never when mocked. */
export interface MobileBotHomeListMockOptions {
  /** Keys of entries off screen: the list does not mount them and has not measured them. */
  readonly hidden?: () => ReadonlyArray<string>;
  /** Called with the entry's key on every scrollToIndex. */
  readonly onScrollToIndex?: (key: string, params: ScrollParams) => void;
  /** Attributes the list's element carries (test ids, pointer events, accessibility). */
  readonly attributes?: (props: Record<string, unknown>) => Record<string, unknown>;
}

/** Height every mounted entry measures at in these tests. */
export const MOCK_HOME_ENTRY_HEIGHT = 40;

/**
 * Stands in for LegendList under Home: it mounts the entries not listed as hidden, reports them
 * measured, and records scrolls by key.
 */
export function mockMobileBotHomeList(options: MobileBotHomeListMockOptions = {}) {
  return {
    LegendList: function LegendList(props: HomeListProps) {
      const hidden = options.hidden?.() ?? [];
      useImperativeHandle(props.ref, () => ({
        getState: () => ({
          data: props.data,
          sizeAtIndex: (index: number) => {
            const key = props.data[index]?.key;
            return key === undefined || hidden.includes(key) ? undefined : MOCK_HOME_ENTRY_HEIGHT;
          },
          positionAtIndex: (index: number) => index * MOCK_HOME_ENTRY_HEIGHT,
        }),
        scrollToIndex: async (params: ScrollParams) => {
          options.onScrollToIndex?.(props.data[params.index]?.key ?? "missing", params);
        },
        scrollToOffset: async () => {},
      }));
      return (
        <div {...(options.attributes?.(props) ?? { "data-testid": props.testID })}>
          {props.data.map((item, index) =>
            hidden.includes(item.key) ? null : (
              <div key={item.key}>{props.renderItem({ item, index })}</div>
            ),
          )}
        </div>
      );
    },
  };
}
