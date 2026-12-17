// The appearance shown: light or dark (Settings ▸ Interface ▸ Color scheme,
// following the system on Auto), the terminal theme for it, and the chrome
// tinted by that theme ("Tint with theme").

import baseTheme from "../../theme.json";
import { colorScheme, computed, effect, setColorScheme, setTheme, signal } from "nsh";
import { settings } from "./settings";
import { builtInThemes, chromeTokens, findTheme, terminalThemeJson, type TerminalTheme } from "./themes";

/** Themes the person made or imported. */
export const customThemes = signal<TerminalTheme[]>([]);

/** The Omarchy system theme while there is one (see omarchyTheme.ts). */
export const omarchyTheme = signal<TerminalTheme | null>(null);

/** Every theme beside the built-ins: the system's, then the person's. */
export const extraThemes = computed<TerminalTheme[]>(() => {
  const system = omarchyTheme();
  return system ? [system, ...customThemes()] : customThemes();
});

/** A theme previewed by the theme picker while it moves over the list. */
export const previewTheme = signal<string | null>(null);

export const appearance = computed<"light" | "dark">(() => {
  const s = settings().colorScheme;
  if (s === "light" || s === "dark") return s;
  return colorScheme() === "light" ? "light" : "dark";
});

export const activeTheme = computed<TerminalTheme>(() => {
  const preview = previewTheme();
  const id = preview ?? (appearance() === "dark" ? settings().darkTheme : settings().lightTheme);
  return (
    findTheme(id, extraThemes()) ??
    builtInThemes.find((t) => t.id === (appearance() === "dark" ? "merino-dark" : "merino-light"))!
  );
});

export const terminalTheme = computed(() =>
  terminalThemeJson(activeTheme(), {
    improveContrast: settings().improveContrast,
    forceThemePalette: settings().forceThemePalette,
    boldBrightColors: settings().boldBrightColors,
  }),
);

/** Applies the color scheme and the chrome tint (call once, in the app root). */
export function applyAppearance() {
  effect(() => {
    const s = settings().colorScheme;
    setColorScheme(s === "auto" ? "system" : s);
  });
  effect(() => {
    const t = activeTheme();
    const tint = settings().tintWithTheme;
    const isDefault = t.id === "merino-dark" || t.id === "merino-light";
    if (!tint || isDefault) {
      setTheme(null);
      return;
    }
    // setTheme replaces the app's theme whole, so the tint goes over a copy
    // of theme.json: every other token (panels, selection, fields) stays.
    const tokens = chromeTokens(t);
    const base = baseTheme.cssVars;
    setTheme({
      cssVars: {
        theme: base.theme,
        light: t.appearance === "light" ? { ...base.light, ...tokens } : base.light,
        dark: t.appearance === "dark" ? { ...base.dark, ...tokens } : base.dark,
      },
    });
  });
}
