import React, { type ComponentRef, type Ref } from "react";
import { Platform, StyleSheet, Text, type TextProps, type TextStyle } from "react-native";
import GoatSourceTextRunNativeComponent from "./GoatSourceTextRunNativeComponent";
import GoatSourceTextNativeComponent from "./GoatSourceTextNativeComponent";
import { flattenStyles } from "./util";

const TextAncestorContext = React.createContext<[boolean, TextStyle]>([false, {}]);

export type SourceTextProps = Omit<TextProps, "onTextLayout" | "onPress" | "onLongPress"> & {
  nativeTextRef?: Ref<ComponentRef<typeof Text>>;
  onSelectionChange?: (event: {
    nativeEvent: { target: number; start: number; end: number };
  }) => void;
};

const FallbackAncestorContext = React.createContext(false);

function FallbackSourceText({ style, children, nativeTextRef, ...props }: SourceTextProps) {
  const isAncestor = React.useContext(FallbackAncestorContext);
  const { onSelectionChange: _onSelectionChange, selectable, ...textProps } = props;
  const resolvedSelectable = selectable ?? (isAncestor ? undefined : true);
  return (
    <FallbackAncestorContext.Provider value={true}>
      <Text ref={nativeTextRef} style={style} selectable={resolvedSelectable} {...textProps}>
        {children}
      </Text>
    </FallbackAncestorContext.Provider>
  );
}

function IosSourceText({ style, children, nativeTextRef: _nativeTextRef, ...props }: SourceTextProps) {
  const [isAncestor, rootStyle] = React.useContext(TextAncestorContext);
  const flattenedStyle = React.useMemo(() => flattenStyles(rootStyle, style), [rootStyle, style]);
  const contextValue = React.useMemo<[boolean, TextStyle]>(
    () => [true, StyleSheet.flatten([rootStyle, style]) ?? {}],
    [rootStyle, style],
  );
  const runs = React.Children.toArray(children).map(
    (
      child,
      index,
    ) => /* oxlint-disable react/no-array-index-key -- Native text runs are stateless positions within the supplied text. */ {
        if (React.isValidElement(child)) return child;
        if (typeof child !== "string" && typeof child !== "number") return null;
        return (
          <GoatSourceTextRunNativeComponent
            key={index}
            style={flattenedStyle}
            {...flattenedStyle}
            text={String(child)}
          />
        );
      } /* oxlint-enable react/no-array-index-key */,
  );
  if (isAncestor) {
    return <TextAncestorContext.Provider value={contextValue}>{runs}</TextAncestorContext.Provider>;
  }
  return (
    <TextAncestorContext.Provider value={contextValue}>
      <GoatSourceTextNativeComponent allowFontScaling selectable {...props} style={flattenedStyle}>
        {runs}
      </GoatSourceTextNativeComponent>
    </TextAncestorContext.Provider>
  );
}

export function SourceText(props: SourceTextProps) {
  if (Platform.OS !== "ios") {
    return <FallbackSourceText {...props} />;
  }
  return <IosSourceText {...props} />;
}
