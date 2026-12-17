// The sidebar (View ▸ Toggle Sidebar), shown by default, as Rex lays it
// out: the window's full height down its left edge on the window's own
// ground, its title bar on top (the sidebar toggle, then Activity, the
// Command Palette and New Tab), then every session: its name as a small
// muted label and its tabs as rows under it (the program's tile, the tab's
// title and where it is), the selected tab lit with its Close. At the
// bottom, Settings and New Session. With the sidebar open the tabs live
// here: there is no toolbar above the panes, which start at the window's
// top.

import { cleanup, computed, LayoutAnimation, platform, Scroll, signal, Text, View } from "nsh";
import { registerTabTarget, tabDropKey } from "../state/paneDrag";
import { TitleBar } from "nsh/base";
import { Menu } from "nsh/desktop";
import * as A from "../nex/actions";
import { currentSessionId, currentTab, sessions } from "../nex/client";
import type { SessionInfo, TabInfo } from "../nex/types";
import { requestCloseSession, requestCloseTab } from "../state/closing";
import { bindingsOf, commandsById, openSettings } from "../state/commands";
import { setSetting, settings } from "../state/settings";
import { newTabWithShell, shellChoices } from "../state/shell";
import { openPalette, overlay, ownWindowControls, windowMaximized } from "../state/ui";
import { color, colorTransition, duration, glassOn, IconButton, motion, selectedGlass, sidebarBevel, translucent, WindowControls, shortcutLabel, StatusDot, TabIconStack } from "../ui";
import { tabActivity, tabTitle, tabTitleParts } from "./titles";
import { TitleLabel } from "./TitleLabel";

/** The sidebar's default width, and how narrow and wide its edge drags it. */
export const SIDEBAR_WIDTH = 260;
const MIN_WIDTH = 180;
const MAX_WIDTH = 420;
const clampWidth = (w: number) => Math.round(Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, w)));

/** While the edge is dragged, the width it is at (saved when let go). */
const liveWidth = signal<number | null>(null);
let resizing: { x: number; width: number } | null = null;

/** Which side the sidebar is on (Toolbar layout ▸ Left or Right). */
export const sidebarSide = computed<"left" | "right">(() => (settings().toolbarLayout === "right" ? "right" : "left"));

/** Whether the sidebar is shown: a sidebar layout, and not hidden. */
export const sidebarOpen = computed(() => {
  const l = settings().toolbarLayout;
  return (l === "left" || l === "right") && settings().sidebarVisible;
});

/** How the pointer's travel widens the sidebar: rightward on the left,
 * leftward on the right. */
const widening = (dx: number) => (sidebarSide() === "right" ? -dx : dx);

/** Whether the sidebar is drawn open: its width slides to and from 0 around
 * the setting's change (closing slides it out, then the layout switches;
 * opening switches the layout with it closed, then slides it in). */
const expanded = signal(true);

/** Shows or hides the sidebar, sliding. Shown from a bar layout (Above or
 * Below), it comes in on the left. */
export function setSidebarVisible(visible: boolean): void {
  if (visible && !sidebarOpen()) {
    const l = settings().toolbarLayout;
    if (l === "above" || l === "below") {
      setSetting("toolbarLayout", "left");
      if (settings().sidebarVisible) {
        // Already marked visible: slide in from closed.
        expanded.set(false);
        setTimeout(() => {
          LayoutAnimation.configureNext(LayoutAnimation.create(duration(motion.sheet), "easeInEaseOut", "opacity"));
          expanded.set(true);
        }, 16);
        return;
      }
    }
  }
  if (visible === settings().sidebarVisible) return;
  const ms = duration(motion.sheet);
  const slide = () => LayoutAnimation.configureNext(LayoutAnimation.create(ms, "easeInEaseOut", "opacity"));
  if (ms === 0) {
    expanded.set(visible);
    setSetting("sidebarVisible", visible);
    return;
  }
  if (!visible) {
    // Once it has slid out (a timer too: the end is not promised).
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      setSetting("sidebarVisible", false);
    };
    LayoutAnimation.configureNext(LayoutAnimation.create(ms, "easeInEaseOut", "opacity"), finish);
    expanded.set(false);
    setTimeout(finish, ms + 40);
  } else {
    expanded.set(false);
    setSetting("sidebarVisible", true);
    setTimeout(() => {
      slide();
      expanded.set(true);
    }, 16);
  }
}

/** The sidebar's width now. */
export const sidebarWidth = computed(() => liveWidth() ?? clampWidth(settings().sidebarWidth ?? SIDEBAR_WIDTH));

/** The pointer moved over the window: follows it while the edge is dragged. */
export function sidebarResizeMove(e: any): void {
  const x = e?.pagePosition?.x;
  if (!resizing || x == null) return;
  liveWidth.set(clampWidth(resizing.width + widening(x - resizing.x)));
}

/** The button was let go: the width is kept. */
export function sidebarResizeEnd(): void {
  if (!resizing) return;
  resizing = null;
  const w = liveWidth();
  liveWidth.set(null);
  if (w != null) setSetting("sidebarWidth", w);
}

/** The sidebar's inner edge (toward the panes): drag to resize,
 * double-press for the default. */
function ResizeEdge() {
  return (
    <View
      testID="sidebar-resize"
      class={`absolute top-0 bottom-0 w-[5px] ${sidebarSide() === "right" ? "left-0" : "right-0"}`}
      style={{ cursor: "col-resize" }}
      onPressDown={(e: any) => {
        const x = e?.pagePosition?.x;
        if (x != null) resizing = { x, width: sidebarWidth() };
      }}
      onPress={(e: any) => {
        if (e?.clicks === 2) setSetting("sidebarWidth", SIDEBAR_WIDTH);
      }}
      onPanEnd={(e) => {
        // A drag made of pan events (no moves reach the window): its end.
        if (resizing && !e.cancelled) liveWidth.set(clampWidth(resizing.width + widening(e.translation.x)));
        sidebarResizeEnd();
      }}
    />
  );
}

function hint(id: string, fallback?: string): string {
  const c = commandsById.get(id);
  const k = c ? bindingsOf(c)[0] : undefined;
  const title = (fallback ?? c?.title ?? "").replace("...", "");
  return k ? `${title} (${shortcutLabel(k)})` : title;
}

function TabRow(props: { session: SessionInfo; tab: TabInfo; index: number }) {
  const lit = computed(() => currentSessionId() === props.session.id && currentTab()?.id === props.tab.id);
  const hovered = signal(false);
  // A pane dragged here moves into this tab.
  let el: any;
  const dropKey = `sidebar-tab-${props.tab.id}`;
  cleanup(registerTabTarget(dropKey, props.tab.id, () => el));
  const dropLit = () => tabDropKey() === dropKey;
  const activity = () => tabActivity(props.tab);
  const menu = () =>
    Menu.popup([
      { label: "Rename Tab…", onSelect: () => openPalette({ kind: "renameTab", tab: props.tab.id }) },
      { label: props.tab.muted ? "Unmute Tab" : "Mute Tab", onSelect: () => A.muteTab(props.tab.id, !props.tab.muted) },
      { type: "separator" },
      { label: "Close Tab", onSelect: () => requestCloseTab(props.tab.id) },
    ]);
  // Lit: Rex's pill of glass; else a wash on hover (with the same 1 pt rim,
  // clear, so the row doesn't shift when lit).
  const fill = () => (lit() ? "" : glassOn() ? "hover:bg-glass-hover" : "hover:bg-tab-hover");
  return (
    <View
      testID={`sidebar-tab-${props.index}`}
      ref={(r: any) => (el = r)}
      role="tab"
      accessibilityLabel={tabTitle(props.tab)}
      accessibilityState={{ selected: lit() }}
      class={`h-[30px] flex-row items-center gap-2 pl-1.5 pr-1 rounded-full ${fill()}`}
      style={
        dropLit()
          ? { ...colorTransition(), borderWidth: 1, borderColor: color("ring"), backgroundColor: translucent(color("ring"), 0.18) }
          : lit()
            ? { ...colorTransition(), ...selectedGlass(), paddingLeft: 7, paddingRight: 5 }
            : { ...colorTransition(), borderWidth: 1, borderColor: "transparent" }
      }
      onMouseEnter={() => hovered.set(true)}
      onMouseLeave={() => hovered.set(false)}
      onPress={(e: any) => {
        if (e?.clicks === 2) return openPalette({ kind: "renameTab", tab: props.tab.id });
        currentSessionId.set(props.session.id);
        void A.selectTab(props.tab.id);
      }}
      onContextMenu={() => void menu()}
    >
      <TabIconStack tab={props.tab} active={lit()} size={22} />
      <TitleLabel class="flex-1" parts={tabTitleParts(props.tab)} mainClass={lit() ? "font-medium text-foreground" : "text-tab-foreground-inactive"} />
      {hovered() ? (
        <IconButton testID={`sidebar-tab-close-${props.index}`} variant="tab" icon="close" label={hint("tab.close", "Close Tab")} onPress={() => requestCloseTab(props.tab.id)} />
      ) : lit() ? (
        <IconButton testID={`sidebar-tab-more-${props.index}`} variant="tab" icon="dots" label="Tab Menu" onPress={() => void menu()} />
      ) : settings().activityInTabs && activity() !== "Idle" ? (
        <View class="w-6 items-center">
          <StatusDot activity={activity()} />
        </View>
      ) : null}
    </View>
  );
}

function SessionGroup(props: { session: SessionInfo; index: number }) {
  const current = computed(() => currentSessionId() === props.session.id);
  const hovered = signal(false);
  const menu = () =>
    Menu.popup([
      { label: "New Tab", onSelect: () => void A.newTab({ session: props.session.id }) },
      { label: "Rename Session…", onSelect: () => openPalette({ kind: "renameSession", session: props.session.id }) },
      { type: "separator" },
      { label: "Close Session", onSelect: () => requestCloseSession(props.session.id) },
    ]);
  return (
    <View class={props.index > 0 ? "mt-4" : ""}>
      <View
        testID={`sidebar-session-${props.index}`}
        role="button"
        accessibilityLabel={`Session ${props.session.name}`}
        accessibilityState={{ selected: current() }}
        class="h-7 flex-row items-center pl-2 pr-1"
        onMouseEnter={() => hovered.set(true)}
        onMouseLeave={() => hovered.set(false)}
        onPress={() => currentSessionId.set(props.session.id)}
        onContextMenu={() => void menu()}
      >
        <Text class={`flex-1 line-clamp-1 text-[12px] ${current() ? "text-fg-secondary" : "text-fg-muted"}`}>{props.session.name}</Text>
        {hovered() ? (
          <IconButton variant="pane" icon="plus" label="New Tab in Session" onPress={() => void A.newTab({ session: props.session.id })} />
        ) : null}
      </View>
      <View class="gap-0.5">
        <Each of={props.session.tabs} key={(t) => t.id}>
          {(t, i) => <TabRow session={props.session} tab={t()} index={i()} />}
        </Each>
      </View>
    </View>
  );
}

export function SessionSidebar() {
  const right = () => sidebarSide() === "right";
  // Hidden, it stays in the layout (Compact) at no width.
  const shown = () => expanded() && settings().sidebarVisible;
  let listEl: any;
  cleanup(registerTabTarget("sidebar-bar", null, () => listEl));
  const shellMenu = () =>
    void Menu.popup(shellChoices().map((c) => ({ label: c.name, onSelect: () => newTabWithShell(c.id) })));
  // Narrowed, the title bar drops secondary buttons (Activity, then Command
  // Palette) instead of clipping + against the sidebar's edge.
  const titleRoom = () =>
    sidebarWidth() - (!right() && platform.os === "macos" ? 80 : 0) - (shellChoices().length > 1 ? 16 : 0);
  const showPalette = () => titleRoom() >= 118;
  const showActivity = () => titleRoom() >= 152;
  return (
    <View
      testID="session-sidebar"
      // Compact panes start at Rex's two-line bevel divider (on the side
      // toward them); comfortable ones float apart.
      class="h-full overflow-hidden"
      style={{ width: shown() ? sidebarWidth() : 0 }}
    >
      {/* Its content keeps its width against the window's edge, so as the
          sidebar narrows it slides out toward that edge rather than
          squeezing. */}
      <View class={`absolute top-0 bottom-0 ${right() ? "left-0" : "right-0"}`} style={{ width: sidebarWidth() }}>
      {/* On the right off macOS, the window's own buttons sit above it, at
          the window's top right corner. */}
      {right() && ownWindowControls ? (
        <TitleBar class="h-[32px]">
          <View class="flex-1 h-full flex-row">
            <View class="flex-1" />
            <WindowControls class="self-start" maximized={windowMaximized()} height={32} />
          </View>
        </TitleBar>
      ) : null}
      {/* Its title bar: it moves the window, and keeps clear of macOS's
          traffic lights; the controls take their presses. The sidebar
          button sits at the window's edge, on either side. */}
      <TitleBar class="h-[40px]">
        <View class={`flex-1 h-full items-center gap-0.5 pl-2 pr-1 ${right() ? "flex-row-reverse" : "flex-row"}`}>
          <IconButton
            variant="toolbar"
            icon={right() ? "sidebarRight" : "sidebar"}
            testID="session-pill"
            label={hint("view.toggleSidebar")}
            onPress={() => setSidebarVisible(false)}
          />
          <View class="flex-1" />
          <View class="flex-row items-center gap-0.5">
          {showActivity() ? (
            <IconButton
              variant="toolbar"
              testID="toolbar-activity"
              icon="eye"
              label={hint("view.toggleActivity", "Show Activity")}
              pressed={overlay()?.kind === "activity"}
              onPress={() => overlay.set(overlay()?.kind === "activity" ? null : { kind: "activity" })}
            />
          ) : null}
          {showPalette() ? (
            <IconButton
              variant="toolbar"
              testID="toolbar-palette"
              icon="command"
              label={hint("app.commandPalette")}
              pressed={overlay()?.kind === "palette"}
              onPress={() => openPalette()}
            />
          ) : null}
          <View class="flex-row items-center" onContextMenu={shellChoices().length > 0 ? shellMenu : undefined}>
            <IconButton variant="toolbar" testID="toolbar-new-tab" icon="plus" label={hint("tab.new")} onPress={() => void A.newTab()} />
            {shellChoices().length > 1 ? (
              <IconButton variant="menu" testID="toolbar-new-tab-shell" icon="chevronDown" label="New Tab with Shell" onPress={shellMenu} />
            ) : null}
          </View>
          </View>
        </View>
      </TitleBar>
      {/* The list's free space: a pane dragged here becomes a tab. */}
      <Scroll
        ref={(r: any) => (listEl = r)}
        class="flex-1 mx-1 rounded-[12px] border border-transparent"
        style={tabDropKey() === "sidebar-bar" ? { ...colorTransition(), borderColor: color("ring"), backgroundColor: translucent(color("ring"), 0.1) } : colorTransition()}
      >
        <View class="px-1 pt-1 pb-2">
          <Each of={sessions()} key={(s) => s.id}>
            {(s, i) => <SessionGroup session={s()} index={i()} />}
          </Each>
        </View>
      </Scroll>
      <View class="h-10 flex-row items-center px-2 gap-0.5">
        <IconButton variant="toolbar" icon="gear" testID="sidebar-settings" label={hint("app.settings")} onPress={() => openSettings()} />
        <View class="flex-1" />
        <IconButton variant="toolbar" icon="stackPlus" testID="sidebar-new-session" label={hint("session.new")} onPress={() => void A.newSession()} />
      </View>
      {settings().paneStyle === "compact" && shown() ? (
        <View
          class={`absolute top-0 bottom-0 w-[2px] ${right() ? "left-0 flex-row-reverse" : "right-0 flex-row"}`}
          style={{ pointerEvents: "none" }}
        >
          <View class="w-px h-full" style={{ backgroundColor: sidebarBevel().inner }} />
          <View class="w-px h-full" style={{ backgroundColor: sidebarBevel().outer }} />
        </View>
      ) : null}
      <ResizeEdge />
      </View>
    </View>
  );
}
