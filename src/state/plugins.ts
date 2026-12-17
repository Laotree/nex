// Rex plugins (rexpluginmarketplace.com): Lua code in ~/.config/nex that
// adds actions and keys, as in Rex. nex-native runs the Lua; this side
// answers what only the app can do: a picker or a text field in the
// Command Palette, a new window (a tab here) or split, the panes' list.
// Plugin actions show in the Command Palette and their keys are bound
// app-wide.

import { computed, signal } from "nsh";
import { Nex } from "nex-native";
import * as A from "../nex/actions";
import { currentSession, currentTab, focusedPaneId, model, paneInfo, tabOfPane } from "../nex/client";
import { layoutPanes, type SplitDirection } from "../nex/types";
import { closeOverlay, openPalette, overlay } from "./ui";
import { showToast } from "./toasts";

export const MARKETPLACE_URL = "https://rexpluginmarketplace.com/";

export interface PluginAction {
  name: string;
  title: string;
  description?: string;
  category?: string;
  keywords?: string;
  plugin: string;
  hidden: boolean;
}

export interface PluginState {
  configDir: string;
  init: boolean;
  installed: string[];
  actions: PluginAction[];
  binds: { key: string; action: string }[];
  errors: string[];
}

export const pluginState = signal<PluginState | null>(null);

/** The actions the palette lists. */
export const pluginActions = computed(() => (pluginState()?.actions ?? []).filter((a) => !a.hidden));

export interface PickItem {
  id: string;
  /** The plugin's own id, given back as it was (a number stays one). */
  value: unknown;
  title: string;
  subtitle?: string;
}

/** The host call the palette is answering, if any. */
export const pluginPrompt = signal<
  | { id: number; kind: "pick"; title: string; placeholder?: string; items: PickItem[]; multiple: boolean }
  | { id: number; kind: "input"; title: string; placeholder?: string; value?: string }
  | null
>(null);

let started = false;

export async function startPlugins() {
  if (started) return;
  started = true;
  await Nex.startPlugins((e: any) => {
    switch (e?.type) {
      case "state":
        // A reload answered any open picker "cancelled": close it.
        if (pluginPrompt()) {
          pluginPrompt.set(null);
          const o = overlay();
          if (o?.kind === "palette" && o.page?.kind === "plugin") closeOverlay();
        }
        pluginState.set(e as PluginState);
        for (const err of (e as PluginState).errors) showToast({ kind: "error", title: "A plugin didn't load", body: err });
        break;
      case "host":
        void answer(e.id, e.kind, e.params ?? {});
        break;
      case "error":
        showToast({ kind: "error", title: `${titleOf(e.action)} failed`, body: String(e.message) });
        break;
      case "log":
        if (e.level === "error" || e.level === "warn") console.warn(`plugin: ${e.message}`);
        break;
    }
  });
}

export function reloadPlugins() {
  Nex.reloadPlugins();
}

function titleOf(name: string) {
  return pluginState()?.actions.find((a) => a.name === name)?.title ?? name;
}

/** The context a Rex action runs with: the focused pane. */
function context() {
  const pane = focusedPaneId();
  return {
    session_id: currentSession()?.id ?? null,
    window_id: currentTab()?.id ?? null,
    block_id: pane,
    client_id: null,
    cwd: paneInfo(pane)?.cwd ?? null,
  };
}

export function runPluginAction(name: string) {
  Nex.runPluginAction(name, context());
}

// Answers from the palette.

export function answerPrompt(value: unknown) {
  const p = pluginPrompt();
  if (!p) return;
  pluginPrompt.set(null);
  Nex.pluginReply(p.id, value == null ? { error: "cancelled" } : { value });
  closeOverlay();
}

/** The palette closed or moved on without an answer: the plugin hears
 * "cancelled". */
export function cancelPromptIfLeft() {
  const p = pluginPrompt();
  if (!p) return;
  const o = overlay();
  const page = o?.kind === "palette" ? o.page : undefined;
  if (page?.kind === "plugin" && page.id === p.id) return;
  pluginPrompt.set(null);
  Nex.pluginReply(p.id, { error: "cancelled" });
}

// What Rex's calls become in Nex: a Rex window is a tab, a block a pane.

const reply = (id: number, value: unknown) => Nex.pluginReply(id, { value });
const fail = (id: number, error: string) => Nex.pluginReply(id, { error });

function quote(arg: string) {
  return /^[\w@%+=:,./-]+$/.test(arg) ? arg : `'${arg.replace(/'/g, `'\\''`)}'`;
}

/** A layout's program, typed into the new pane's shell (so it runs with
 * the person's PATH, and the shell remains when it ends). */
function typedInput(layout: any): string | null {
  const o = layout?.options ?? {};
  if (Array.isArray(o.command) && o.command.length) return `${o.command.map((a: unknown) => quote(String(a))).join(" ")}\n`;
  if (typeof o.command === "string" && o.command) return `${o.command}\n`;
  if (typeof o.initial_input === "string" && o.initial_input) return o.initial_input;
  return null;
}

function blocks(sessionId: number | null) {
  const out: Record<string, unknown>[] = [];
  for (const s of model().sessions) {
    if (sessionId != null && s.id !== sessionId) continue;
    for (const t of s.tabs) {
      for (const p of layoutPanes(t.layout)) {
        const info = paneInfo(p);
        out.push({ block_id: p, window_id: t.id, session_id: s.id, label: info?.name ?? null, title: info?.title ?? "", focused: t.focused === p });
      }
    }
  }
  return out;
}

async function answer(id: number, kind: string, params: any) {
  try {
    switch (kind) {
      case "pick": {
        const items: PickItem[] = (params.items ?? []).map((it: any) =>
          typeof it === "string" ? { id: it, value: it, title: it } : { id: String(it.id ?? it.title), value: it.id ?? it.title, title: String(it.title ?? it.id), subtitle: it.subtitle ?? it.description },
        );
        pluginPrompt.set({ id, kind: "pick", title: params.title ?? "Choose", placeholder: params.placeholder, items, multiple: !!params.multiple });
        openPalette({ kind: "plugin", id });
        return;
      }
      case "input":
        pluginPrompt.set({ id, kind: "input", title: params.title ?? params.prompt ?? "Enter a value", placeholder: params.placeholder, value: params.default ?? params.value });
        openPalette({ kind: "plugin", id });
        return;
      case "new_window": {
        const session = params.session_id ?? currentSession()?.id;
        if (session == null) return fail(id, "there is no session");
        const layout = params.layout ?? {};
        const reply_ = (await Nex.request({ NewTab: { session, cwd: layout.options?.cwd ?? null, after: null, command: null } })) as { Tab?: [number, number] };
        if (!reply_?.Tab) return fail(id, "could not open a tab");
        const [tab, pane] = reply_.Tab;
        const label = params.window_label ?? layout.label;
        if (label) await A.renameTab(tab, String(label));
        if (layout.label) await A.renamePane(pane, String(layout.label));
        const input = typedInput(layout);
        if (input) Nex.sendText(pane, input);
        return reply(id, { window_id: tab, block_ids: [pane] });
      }
      case "new_split": {
        const anchor = params.anchor_id ?? focusedPaneId();
        if (anchor == null || !tabOfPane(anchor)) return fail(id, "there is no pane to split");
        const vertical = params.direction === "vertical";
        const before = params.side === "before";
        const direction: SplitDirection = vertical ? (before ? "Up" : "Down") : before ? "Left" : "Right";
        // Rex's ratio is what the anchor keeps; Nex's share is the new pane's.
        const share = typeof params.ratio === "number" ? Math.min(0.9, Math.max(0.1, 1 - params.ratio)) : null;
        const layout = params.layout ?? {};
        const r = (await Nex.request({ Split: { pane: anchor, direction, share, cwd: layout.options?.cwd ?? null } })) as { Pane?: number };
        if (r?.Pane == null) return fail(id, "could not split the pane");
        if (layout.label) await A.renamePane(r.Pane, String(layout.label));
        const input = typedInput(layout);
        if (input) Nex.sendText(r.Pane, input);
        if (params.focus === false) await Nex.request({ FocusPane: { pane: anchor } });
        return reply(id, { block_ids: [r.Pane] });
      }
      case "list_blocks":
        return reply(id, { blocks: blocks(params.session_id ?? null) });
      case "block_close":
        await Nex.request({ ClosePane: { pane: params.block_id } });
        return reply(id, {});
      case "focus_block":
        await Nex.request({ FocusPane: { pane: params.block_id } });
        return reply(id, {});
      case "block_method": {
        const info = paneInfo(params.block_id);
        if (!info) return fail(id, "there is no such pane");
        if (params.method === "process") return reply(id, { foreground: { cwd: info.cwd, command: info.program, pid: info.pid } });
        if (params.method === "pwd") return reply(id, { pwd: info.cwd });
        return fail(id, `Nex does not support block.${params.method} yet`);
      }
      default:
        return fail(id, `Nex does not support ${kind} yet`);
    }
  } catch (e) {
    fail(id, String((e as Error)?.message ?? e));
  }
}
