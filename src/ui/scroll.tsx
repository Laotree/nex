// A horizontal scroll row inside a vertically scrolling page. On Windows
// a mouse wheel has only a vertical axis and the page around the row takes
// it, so the row turns wheel turns over its content into sideways motion.
// A row that fits its viewport leaves the wheel to the page.

import { platform, Scroll, signal, View, type JSX, type ScrollRef, type WheelEvent } from "nsh";

/** Points in one mouse wheel line on Windows, where the vertical wheel is mapped. */
const LINE_HEIGHT = 16;

export function WheelScroll(props: { testID?: string; class?: string; contentClass?: string; children?: JSX.Element }) {
  let scroller: ScrollRef | undefined;
  let offset = 0;
  let max = 0;
  const viewport = signal(0);
  const content = signal(0);
  const overflowing = () => content() > viewport() + 0.5;
  const measure = (viewportWidth: number, contentWidth: number) => {
    viewport.set(viewportWidth);
    content.set(contentWidth);
    max = Math.max(0, contentWidth - viewportWidth);
  };
  const onWheel = (e: WheelEvent) => {
    const delta = e.delta.x !== 0 ? e.delta.x : e.delta.y;
    const distance = delta * (e.deltaMode === "lines" ? LINE_HEIGHT : 1);
    if (distance === 0) return;
    const next = Math.min(max, Math.max(0, offset + distance));
    if (next === offset) return;
    offset = next;
    scroller?.scrollTo({ x: next, animated: false });
  };
  return (
    <Scroll
      horizontal
      class={props.class}
      testID={props.testID}
      ref={(r) => (scroller = r)}
      onLayout={(e) => measure(e.bounds.size.width, content())}
      onScroll={(e) => {
        offset = e.offset.x;
        measure(e.size.width, e.contentSize.width);
      }}
    >
      <View
        class={`flex-row ${props.contentClass ?? ""}`}
        onLayout={(e) => measure(viewport(), e.bounds.size.width)}
        onWheel={platform.os === "windows" && overflowing() ? onWheel : undefined}
      >
        {props.children}
      </View>
    </Scroll>
  );
}
