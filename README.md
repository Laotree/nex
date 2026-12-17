<p align="center"><img src="assets/icons/nex-icon-green-black.svg" alt="Nex" width="128"></p>

<h1 align="center">Nex</h1>

<p align="center">
  <b>A cross-platform terminal for macOS, Windows and Linux.</b><br>
  English · <a href="README.zh-CN.md">简体中文</a>
</p>

<table>
  <tr><td colspan="2"><img src="website/public/window-sidebar.webp" alt="Nex: sessions in the sidebar, and a tab split into three panes"></td></tr>
  <tr>
    <td width="50%"><img src="website/public/window-toolbar.webp" alt="The tabs along the top of the window"></td>
    <td width="50%"><img src="website/public/window-compact.webp" alt="Compact panes, edge to edge with thin lines between them"></td>
  </tr>
</table>

Nex is an open-source clone of [Rex](https://www.superlogical.com/rex), built to try out what [NSH](https://nsh.dev) can
do.

## Install

macOS (Apple silicon) and Linux (x86_64):

```sh
curl -fsSL https://huacnlee.github.io/nex/install.sh | sh
```

Windows (x86_64), in PowerShell:

```powershell
irm https://huacnlee.github.io/nex/install.ps1 | iex
```

Nex then updates itself.

## Features

- **Your programs keep running** when you close the window. Open Nex again and they are where you left them.
- **Sessions, tabs and splits** to keep each project together.
- **Command Palette** for every action: type a few letters of its name.
- **Agent activity**: see which coding agents are working, waiting for you or done.
- **Themes**: built-in ones, a theme editor, and your Ghostty or iTerm2 themes.
- **Ghostty's terminal engine** inside.

## Plugins

Nex runs the action plugins from the [Rex plugin marketplace](https://rexpluginmarketplace.com/), such as DiffDeck and Linear. Put a plugin in `~/.config/nex/plugins/` (on Windows, `%APPDATA%\nex\plugins\`) and load it from `~/.config/nex/init.lua`, as the plugin's page shows for Rex:

```sh
git clone https://github.com/sab1tm/rex-diffdeck ~/.config/nex/plugins/diffdeck
echo 'require("plugins.diffdeck").setup()' >> ~/.config/nex/init.lua
```

Then choose Reload Plugins in the Command Palette. The plugin's actions appear in the Command Palette. Settings ▸ Plugins lists what loaded and any errors. A Rex window opens as a tab in Nex. Plugins that need the `rex` command or Rex's server (Revyl, Tuist, rex-crew) don't work yet.

## Shortcuts

| Action | macOS | Windows / Linux |
|---|---|---|
| Command Palette | ⇧⌘P | Ctrl+Shift+P |
| New tab | ⌘T | Ctrl+Shift+T |
| Split right / down | ⌘D / ⇧⌘D | Ctrl+Shift+D / Ctrl+Shift+E |
| Zoom pane | ⇧⌘Enter | Ctrl+Shift+Z |
| Change session | ⌘K | Ctrl+Shift+K |
| Find | ⌘F | Ctrl+Shift+F |

See and change all of them in Settings → Shortcuts, where you can also choose the [Omarchy](https://omarchy.org) keymap
(the default on Linux).

## Privacy

Nex counts, anonymously, which of its screens are opened and a few actions such as splitting a pane, with its version and
your system's. It never sends what is in a terminal, nor names or paths. Turn it off in Settings → General → Share
anonymous usage.

## Uninstall

macOS and Linux:

```sh
curl -fsSL https://huacnlee.github.io/nex/install.sh | sh -s -- --uninstall
```

Windows:

```powershell
& ([scriptblock]::Create((irm https://huacnlee.github.io/nex/install.ps1))) -Uninstall
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits

[Native Shell](https://nsh.dev), [Ghostty](https://ghostty.org)'s libghostty-vt, [Lucide](https://lucide.dev) icons, and
the design of [Rex](https://www.superlogical.com/rex).

Nex is an independent project, not affiliated with, endorsed by or supported by Superlogical or the authors of Rex.
