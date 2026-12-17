// Rex plugins (src/state/plugins.ts): an action from init.lua shows in the
// Command Palette, its rex.ui.pick is answered from the palette, and
// backing out tells the plugin "cancelled".
//
//   XDG_CONFIG_HOME=tests/fixtures/plugins-config NEX_HOME=<temp dir> NEX_NO_DAEMON=1 nsh test tests/plugins.test.tsx

import { expect, open, test } from "nsh/test";

async function openPalette() {
  const app = await open("../App.tsx", {
    platform: "macos",
    width: 1200,
    height: 720,
    storage: { "nex.settings.v1": JSON.stringify({ onboarded: true, revision: 7 }) },
  });
  await app.waitFor("id:toolbar-palette", { timeout: 20000 });
  await app.press("id:toolbar-palette");
  await app.type("id:palette-input", "fruit");
  await app.waitFor("id:palette-row-plugin.hello", { timeout: 10000 });
  await app.press("id:palette-row-plugin.hello");
  await app.waitFor("id:palette-row-p-pear", { timeout: 10000 });
  return app;
}

test("a plugin's action runs from the palette and its picker answers", async () => {
  const app = await openPalette();
  await app.press("id:palette-row-p-pear");
  await app.waitFor("text:picked pear", { timeout: 10000 });
  expect(true).toBe(true);
});

test("closing the picker tells the plugin it was cancelled", async () => {
  const app = await openPalette();
  await app.press("id:palette-backdrop");
  await app.waitFor("text:picked cancelled", { timeout: 10000 });
  expect(true).toBe(true);
});
