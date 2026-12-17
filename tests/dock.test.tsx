// Docking: a pane dragged by its header onto another pane's edge goes
// beside it there. Its own file: a server of its own, no earlier tests' panes.
// (Super-dragging a terminal goes by its mouse moves, which a headless drag,
// made of pan events, doesn't send: that one is tried in a real window.)
//
//   NEX_HOME=<temp dir> NEX_NO_DAEMON=1 nsh test tests/dock.test.tsx

import { expect, open, test } from "nsh/test";

test("dragging a pane's header onto another's lower half docks it below", async () => {
  const app = await open("../App.tsx", {
    platform: "windows",
    width: 1302,
    height: 760,
    storage: { "nex.settings.v1": JSON.stringify({ onboarded: true, keymap: "default", sidebarVisible: false, revision: 4 }) },
  });
  await app.waitFor("id:tab-0", { timeout: 20000 });
  await app.press("label:Split Right (Ctrl+Shift+D)");
  await app.waitUntil(() => app.count("id:pane-header") === 2, { timeout: 10000 });
  const left = app.layout("id:pane-header >> nth=0")!;
  const right = app.layout("id:pane-title >> nth=1")!;
  const area = app.layout("id:pane-area")!;
  expect(right.x > left.x).toBe(true);
  // By the right pane's title into the left pane's lower part (the rest of
  // the header drags the window).
  await app.drag(
    "id:pane-title >> nth=1",
    { x: left.x + left.width / 2 - (right.x + right.width / 2), y: area.y + area.height * 0.85 - (right.y + right.height / 2) },
    { hold: 150 },
  );
  // Stacked now: the headers share their left edge, one above the other.
  await app.waitUntil(
    () => {
      const a = app.layout("id:pane-header >> nth=0");
      const b = app.layout("id:pane-header >> nth=1");
      return !!a && !!b && Math.abs(a.x - b.x) < 2 && Math.abs(a.y - b.y) > 50;
    },
    { timeout: 10000 },
  );
});


test("dragging a pane's header onto the tab bar makes it a tab of its own", async () => {
  const app = await open("../App.tsx", {
    platform: "windows",
    width: 1302,
    height: 760,
    storage: { "nex.settings.v1": JSON.stringify({ onboarded: true, keymap: "default", sidebarVisible: false, revision: 4 }) },
  });
  await app.waitFor("id:tab-0", { timeout: 20000 });
  const panes = app.count("id:pane-header");
  await app.press("label:Split Right (Ctrl+Shift+D) >> nth=0");
  await app.waitUntil(() => app.count("id:pane-header") === Math.max(2, panes + 1), { timeout: 10000 });
  const before = app.count("id:pane-terminal");
  const last = app.count("id:pane-header") - 1;
  const header = app.layout(`id:pane-title >> nth=${last}`)!;
  const tab = app.layout("id:tab-0")!;
  // To the bar's free space, right of the only tab.
  const to = { x: tab.x + tab.width + 120, y: tab.y + tab.height / 2 };
  await app.drag(`id:pane-title >> nth=${last}`, { x: to.x - (header.x + header.width / 2), y: to.y - (header.y + header.height / 2) }, { hold: 150 });
  await app.waitFor("id:tab-1", { timeout: 10000 });
  // The first tab is left with one pane fewer. (The file's tests share a
  // server: earlier tests' panes are there too.)
  await app.press("id:tab-0");
  await app.waitUntil(() => app.count("id:pane-terminal") === before - 1, { timeout: 10000 });
});

test("pressing a pane header's free space past its title moves no pane", async () => {
  const app = await open("../App.tsx", {
    platform: "windows",
    width: 1302,
    height: 760,
    storage: { "nex.settings.v1": JSON.stringify({ onboarded: true, keymap: "default", sidebarVisible: false, revision: 4 }) },
  });
  await app.waitFor("id:tab-0", { timeout: 20000 });
  const panes = app.count("id:pane-header");
  await app.press("label:Split Right (Ctrl+Shift+D) >> nth=0");
  await app.waitUntil(() => app.count("id:pane-header") === Math.max(2, panes + 1), { timeout: 10000 });
  const last = app.count("id:pane-header") - 1;
  const header = app.layout(`id:pane-header >> nth=${last}`)!;
  const title = app.layout(`id:pane-title >> nth=${last}`)!;
  const area = app.layout("id:pane-area")!;
  // The header's middle is free space, right of the title: it drags the
  // window (the title bar), not the pane.
  expect(header.x + header.width / 2 > title.x + title.width).toBe(true);
  await app.drag(`id:pane-header >> nth=${last}`, { x: area.x + 40 - (header.x + header.width / 2), y: area.y + area.height * 0.85 - (header.y + header.height / 2) }, { hold: 150 });
  await new Promise((r) => setTimeout(r, 600));
  const after = app.layout(`id:pane-header >> nth=${last}`)!;
  expect(Math.abs(after.x - header.x) < 2 && Math.abs(after.y - header.y) < 2).toBe(true);
});
