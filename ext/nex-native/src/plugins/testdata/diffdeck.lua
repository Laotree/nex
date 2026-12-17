-- From https://github.com/sab1tm/rex-diffdeck (MIT, Copyright (c) 2026 Sabit Murzaliev), unchanged: a test fixture.
-- DiffDeck for Rex
-- Adds a "Toggle DiffDeck" action: a pane on the right that shows the
-- uncommitted Git changes of the folder the current terminal is in.
--
--   require("plugins.diffdeck").setup{ key = "alt+cmd+g" }
--
-- Options:
--   key    bind the action to this key (default: no key)
--   ratio  share of the width the current pane keeps (default: 0.6)

local M = {}

local SHELL = "com.superlogical.terminal.shell"
local LABEL = "diffdeck"
local INSTALL = {
  brew = "brew install --cask sab1tm/tap/diffdeck",
  script = "curl -fsSL https://raw.githubusercontent.com/sab1tm/diffdeck/main/install.sh | sh",
}

local options = { ratio = 0.6 }

-- Runs a command in the person's login shell, so PATH matches their terminal.
local function login_shell(command)
  local shell = os.getenv("SHELL") or "/bin/sh"
  return { shell, "-lc", command }
end

-- Reports which of diffdeck and brew the login shell can find.
local function installed()
  local r = rex.exec(login_shell(
    "command -v diffdeck >/dev/null && echo diffdeck; command -v brew >/dev/null && echo brew"
  ), { timeout = 10 })
  local found = {}
  for name in ((r and r.stdout) or ""):gmatch("%S+") do
    found[name] = true
  end
  return found
end

-- Turns a file:// URL reported through OSC 7 into a plain path.
local function from_url(url)
  local path = url:gsub("^file://[^/]*", "")
  return (path:gsub("%%(%x%x)", function(hex)
    return string.char(tonumber(hex, 16))
  end))
end

-- Returns the directory of the program running in the block, if known.
-- Uses rex.call because Rex 1.0.1 has no callable rex.block(id) handle.
local function directory(session_id, block_id)
  local process, process_err = rex.call("block.method", { session_id = session_id, block_id = block_id, method = "process" })
  if process and process.foreground and process.foreground.cwd then
    return process.foreground.cwd
  end
  local reported, pwd_err = rex.call("block.method", { session_id = session_id, block_id = block_id, method = "pwd" })
  if reported and reported.pwd then
    return from_url(reported.pwd)
  end
  if process_err ~= nil and pwd_err ~= nil then
    error("Could not find the pane's directory: " .. tostring(process_err) .. "; " .. tostring(pwd_err), 0)
  end
end

-- Returns the DiffDeck pane in the same window as block_id, if there is one.
local function find_pane(block_id)
  local list, err = rex.session.list_blocks{}
  if err ~= nil then error(err, 0) end
  local window
  for _, b in ipairs(list.blocks) do
    if b.block_id == block_id then window = b.window_id end
  end
  for _, b in ipairs(list.blocks) do
    if b.label == LABEL and b.window_id == window then return b.block_id end
  end
end

-- Asks how to install DiffDeck. Returns the shell command, or nil if cancelled.
local function ask_install(found)
  local items = {}
  if found.brew then
    items[#items + 1] = { id = "brew", title = "Install with Homebrew", subtitle = INSTALL.brew }
  end
  items[#items + 1] = { id = "script", title = "Install with the install script", subtitle = INSTALL.script }
  local choice, why = rex.ui.pick{ title = "DiffDeck is not installed", items = items }
  if choice == nil then
    if why == "cancelled" then return nil end
    error("DiffDeck is not installed. Install it with: " .. INSTALL.script, 0)
  end
  return INSTALL[choice]
end

function M.toggle(block_id, session_id)
  local open = find_pane(block_id)
  if open then
    local _, err = rex.call("block.close", { session_id = session_id, block_id = open })
    if err ~= nil then error(err, 0) end
    return { closed = open }
  end

  local command = { "diffdeck" }
  local found = installed()
  if not found.diffdeck then
    local install = ask_install(found)
    if install == nil then return end
    command = login_shell(install .. " && exec diffdeck")
  end

  local pane, err = rex.session.new_split{
    anchor_id = block_id,
    direction = "horizontal",
    side = "after",
    ratio = options.ratio,
    focus = true,
    layout = rex.layout.block{
      flavor = SHELL,
      label = LABEL,
      options = { command = command, cwd = directory(session_id, block_id) },
    },
  }
  if err ~= nil then error(err, 0) end
  return { opened = pane.block_ids[1] }
end

function M.setup(opts)
  opts = opts or {}
  if opts.ratio then options.ratio = opts.ratio end

  rex.action{
    name = "diffdeck_toggle",
    title = "Toggle DiffDeck",
    description = "Show the uncommitted Git changes of this folder in a pane on the right.",
    keywords = "git diff changes review",
    run = function(ctx)
      return M.toggle(ctx.block_id, ctx.session_id)
    end,
  }

  if opts.key then rex.bind(opts.key, "diffdeck_toggle") end
  return M
end

return M
