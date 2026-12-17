// Rex's font chooser (Settings ▸ Terminal ▸ Choose…): a capsule button
// that opens a popover with a search field over a list of families, the
// current one checked. Suggested families can lead under a header of their
// own; a long list shows its first rows until a search narrows it. A typed
// name the list doesn't have is offered as a row of its own, so any
// installed family can be used.

import { computed, Scroll, signal, Text, View } from "nsh";
import { Button as BaseButton, Popover } from "nsh/base";
import { Segmented } from "./controls";
import { EmptyRow, PanelFrame, PanelHeader, PanelRow, PanelSearch, PanelSeparator } from "./panel";
import { colorTransition } from "./tokens";

export function FontPicker(props: {
  /** The family in use; empty for the default. */
  value: string;
  onChange: (family: string) => void;
  families: string[];
  /** When set, shows a Monospaced / All Fonts filter; `families` is the
   * monospaced list and `allFamilies` is every installed family. */
  allFamilies?: string[];
  /** Families listed first, under "Suggested" (omitted from the rest). */
  suggested?: string[];
  /** The most rows the list shows at once; a search reaches the others. */
  limit?: number;
  /** The name the default row shows ("Default (Cascadia Mono)"); without it there is no default row. */
  defaultLabel?: string;
  label: string;
  buttonLabel?: string;
  testID?: string;
}) {
  const open = signal(false);
  const query = signal("");
  const tab = signal<"mono" | "all">("mono");
  const hasTabs = () => (props.allFamilies?.length ?? 0) > 0;
  const activeFamilies = () => (hasTabs() && tab() === "all" ? props.allFamilies! : props.families);
  const suggested = () => (hasTabs() && tab() === "all" ? [] : (props.suggested ?? []));
  const all = computed(() => {
    const lead = suggested();
    const list = activeFamilies();
    return lead.length ? [...lead, ...list.filter((f) => !lead.includes(f))] : list;
  });
  const matches = computed(() => {
    const q = query().trim().toLowerCase();
    return q ? all().filter((f) => f.toLowerCase().includes(q)) : all();
  });
  /** Whether the suggested families lead under headers (no search). */
  const grouped = () => suggested().length > 0 && !query().trim();
  /** The rows the list shows: the matches up to the limit (no limit on Monospaced). */
  const shown = () => {
    const limit = hasTabs() && tab() === "mono" ? Infinity : (props.limit ?? Infinity);
    return matches().length > limit ? matches().slice(0, limit) : matches();
  };
  const more = () => matches().length - shown().length;
  const typed = () => {
    const q = query().trim();
    return q && !all().some((f) => f.toLowerCase() === q.toLowerCase()) ? q : null;
  };
  const row = (f: string) => <PanelRow label={f} trailingCheck={props.value === f} selected={props.value === f} onPress={() => choose(f)} />;
  const choose = (family: string) => {
    props.onChange(family);
    open.set(false);
    query.set("");
  };
  return (
    <Popover
      open={open()}
      onOpenChange={(e) => open.set(e.open)}
      placement="bottom"
      align="end"
      offset={6}
      trigger={
        <BaseButton
          testID={props.testID}
          accessibilityLabel={props.label}
          class="h-6 px-3 rounded-full bg-button hover:bg-segment-selected active:bg-segment-track items-center justify-center focus-visible:outline-2 focus-visible:outline-ring"
          style={colorTransition()}
        >
          <Text class="text-[13px] text-foreground">{props.buttonLabel ?? "Choose…"}</Text>
        </BaseButton>
      }
    >
      <PanelFrame width={287} enter="none">
        <PanelSearch placeholder="Search fonts" value={query()} onChange={(v) => query.set(v)} onSubmit={() => typed() && choose(typed()!)} />
        {hasTabs() ? (
          <View class="mt-1.5">
            <Segmented
              fullWidth
              label="Font filter"
              testID="font-picker-filter"
              value={tab()}
              options={[
                { value: "mono", label: "Monospaced" },
                { value: "all", label: "All Fonts" },
              ]}
              onChange={(v) => tab.set(v)}
            />
          </View>
        ) : null}
        <PanelSeparator />
        <Scroll style={{ maxHeight: 300 }}>
          <View>
            {props.defaultLabel && !query().trim() ? (
              <PanelRow label={props.defaultLabel} trailingCheck={!props.value} selected={!props.value} onPress={() => choose("")} />
            ) : null}
            {grouped() ? <PanelHeader title="Suggested" /> : null}
            {(grouped() ? shown().slice(0, suggested().length) : []).map(row)}
            {grouped() && shown().length > suggested().length ? <PanelSeparator /> : null}
            {grouped() && shown().length > suggested().length ? <PanelHeader title="All Fonts" /> : null}
            {(grouped() ? shown().slice(suggested().length) : shown()).map(row)}
            {more() > 0 ? <EmptyRow text={`${more()} more — search to find them`} /> : null}
            {typed() ? <PanelRow label={`Use “${typed()}”`} onPress={() => choose(typed()!)} /> : null}
            {matches().length === 0 && !typed() ? <EmptyRow text="No Fonts" /> : null}
          </View>
        </Scroll>
      </PanelFrame>
    </Popover>
  );
}
