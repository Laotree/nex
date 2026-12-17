// Settings ▸ Plugins: the Rex plugins Nex loaded from ~/.config/nex, the
// actions each one adds, what failed to load, and where to find more
// (rexpluginmarketplace.com). Nex runs Rex's action plugins: install one
// into ~/.config/nex/plugins/ and require it from init.lua, as in Rex.

import { Clipboard, openUrl, View } from "nsh";
import { MARKETPLACE_URL, pluginState, reloadPlugins } from "../state/plugins";
import { showToast } from "../state/toasts";
import { Button, Card, Row, Section, Value } from "../ui";

export function PluginsPage() {
  const state = () => pluginState();
  const groups = () => {
    const by = new Map<string, { title: string; keys: string[] }[]>();
    const s = state();
    for (const a of s?.actions ?? []) {
      if (a.hidden) continue;
      const list = by.get(a.plugin) ?? [];
      list.push({ title: a.title, keys: (s?.binds ?? []).filter((b) => b.action === a.name).map((b) => b.key) });
      by.set(a.plugin, list);
    }
    return [...by.entries()];
  };
  const notLoaded = () => {
    const loaded = new Set(groups().map(([p]) => p));
    return (state()?.installed ?? []).filter((p) => !loaded.has(p));
  };
  const copyDir = async () => {
    await Clipboard.writeText(state()?.configDir ?? "");
    showToast({ kind: "success", title: "Path copied" }, 2500);
  };
  return (
    <View testID="page-plugins">
      <Section title="Rex Plugins" footnote="Nex runs Rex's action plugins: install one into plugins/, then require it from init.lua, as the plugin's page shows.">
        <Card>
          <Row first label="Find plugins" description="rexpluginmarketplace.com" control={<Button label="Open" icon="link" onPress={() => openUrl(MARKETPLACE_URL)} />} />
          <Row
            label="Config folder"
            description={state()?.init ? "init.lua loaded" : "No init.lua yet"}
            control={<Button label="Copy Path" onPress={() => void copyDir()} />}
          />
          <Row label="Reload" description="After editing init.lua or a plugin." control={<Button testID="plugins-reload" label="Reload Plugins" icon="refresh" onPress={() => reloadPlugins()} />} />
        </Card>
      </Section>
      {(state()?.errors ?? []).length ? (
        <Section title="Errors">
          <Card>
            {(state()?.errors ?? []).map((e, i) => (
              <Row first={i === 0} label="Could not load" description={e} />
            ))}
          </Card>
        </Section>
      ) : null}
      {groups().length === 0 ? (
        <Section title="Loaded">
          <Card>
            <Row first label="No plugins loaded" description={`Plugins add actions to the Command Palette. Folder: ${state()?.configDir ?? "~/.config/nex"}`} />
          </Card>
        </Section>
      ) : (
        groups().map(([plugin, actions]) => (
          <Section title={plugin}>
            <Card>
              {actions.map((a, i) => (
                <Row first={i === 0} label={a.title} control={a.keys.length ? <Value text={a.keys.join(", ")} mono /> : undefined} />
              ))}
            </Card>
          </Section>
        ))
      )}
      {notLoaded().length ? (
        <Section title="Installed, Not Loaded">
          <Card>
            {notLoaded().map((p, i) => (
              <Row first={i === 0} label={p} description={`Add require("plugins.${p}").setup() to init.lua.`} />
            ))}
          </Card>
        </Section>
      ) : null}
    </View>
  );
}
