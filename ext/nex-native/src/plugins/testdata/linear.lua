-- From https://github.com/bedirhangull/rex-linear (MIT, Copyright (c) 2026 bedirhangull), unchanged: a test fixture.
-- Linear for Rex
--
-- Pick one of your Linear issues from the command palette. The issue moves
-- to In Progress and a window opens for it, named after it.
--
--   require("plugins.linear").setup{
--     dir     = "~/code/app",
--     command = "git switch -c {branch} 2>/dev/null || git switch {branch}",
--   }
--
-- The README lists every option and says where the API key goes.

local M = {}

local SHELL = "com.superlogical.terminal.shell"
local API = "https://api.linear.app/graphql"

-- What `setup` can change. The README describes each one.
local config = {
  team = false,                          -- a team key such as "ENG", or false for every team
  states = { "unstarted", "started" },   -- workflow state types to list
  limit = 50,                            -- how many issues to ask for
  start = true,                          -- move a picked issue to In Progress
  dir = false,                           -- folder the issue's window opens in
  command = false,                       -- typed into the window and run
  bind = false,                          -- a key for "Linear: Start an Issue"
  key_command = false,                   -- a command that prints the API key
  on_pick = false,                       -- function(issue, ctx), in place of opening a window
}

local function fail(message)
  error("Linear: " .. message, 0)
end

local function trim(text)
  return (tostring(text or ""):gsub("^%s+", ""):gsub("%s+$", ""))
end

---------------------------------------------------------------------------
-- Talking to Linear
---------------------------------------------------------------------------

-- The key is looked for in three places, in this order: the command in
-- `key_command`, the LINEAR_API_KEY environment variable, and a macOS
-- Keychain item named linear-api-key.
local function find_key()
  if config.key_command then
    local r, err = rex.exec(config.key_command, { timeout = 15 })
    if not r then fail("key_command could not run: " .. tostring(err)) end
    local key = trim(r.stdout)
    if not r.ok or key == "" then
      fail("key_command did not print a key. " .. trim(r.stderr))
    end
    return key
  end

  local key = trim(os.getenv("LINEAR_API_KEY"))
  if key ~= "" then return key end

  local r = rex.exec({ "/usr/bin/security", "find-generic-password", "-s", "linear-api-key", "-w" }, { timeout = 15 })
  if r and r.ok and trim(r.stdout) ~= "" then return trim(r.stdout) end

  fail("no API key found. The README says where to put it.")
end

-- One action sends several requests, and a password manager can take a
-- second to answer. So the key is held in memory for up to HOLD seconds,
-- which is as long as an action may run. It is never written anywhere.
local HOLD = 30
local held, held_at

local function api_key()
  if held and os.time() - held_at < HOLD then return held end
  held = nil

  local key = find_key()
  -- A key is one line. Anything else would not reach Linear as a header.
  if key:find("%c") then fail("the API key has a line break or a control character in it") end

  held, held_at = key, os.time()
  return key
end

-- Sends one GraphQL request and returns its `data`.
local function request(query, variables)
  local body, encode_err = rex.json.encode({ query = query, variables = variables })
  if not body then fail("could not build the request: " .. tostring(encode_err)) end

  -- curl reads the header from standard input, as a config file. Given as an
  -- argument, the key would show in the machine's process list.
  local key = api_key():gsub('[\\"]', "\\%0")
  local r, run_err = rex.exec({
    "curl", "--silent", "--show-error", "--max-time", "20",
    "--config", "-",
    "--header", "Content-Type: application/json",
    "--data-binary", body,
    API,
  }, { stdin = 'header = "Authorization: ' .. key .. '"\n', timeout = 25 })
  if not r then fail("curl could not run: " .. tostring(run_err)) end
  if not r.ok then fail("could not reach Linear. " .. trim(r.stderr)) end

  local reply = rex.json.decode(r.stdout)
  if type(reply) ~= "table" then fail("the answer from Linear was not JSON") end

  local problem = reply.errors and reply.errors[1]
  if problem then
    local more = problem.extensions or {}
    if more.code == "AUTHENTICATION_ERROR" then
      held = nil
      fail("the API key was not accepted")
    end
    fail(more.userPresentableMessage or problem.message or "the request failed")
  end
  if type(reply.data) ~= "table" then fail("the answer from Linear had no data") end
  return reply.data
end

local ISSUE = "identifier title url branchName priorityLabel updatedAt state { name type } team { key }"

-- An issue as the rest of this file, `command` and `on_pick` see it.
local function issue_from(node)
  local state = node.state or {}
  return {
    id = node.identifier,
    title = trim((node.title or ""):gsub("%c", " ")),
    url = node.url or "",
    branch = node.branchName or "",
    priority = node.priorityLabel or "",
    updated = (node.updatedAt or ""):sub(1, 10),
    state = state.name or "",
    state_type = state.type or "",
    team = (node.team or {}).key or "",
  }
end

--- Your assigned issues in the configured states, most recently updated first.
function M.issues()
  local filter = { state = { type = { ["in"] = config.states } } }
  if config.team then filter.team = { key = { eq = config.team } } end

  local data = request(
    "query($filter: IssueFilter, $first: Int) { viewer { assignedIssues(first: $first, orderBy: updatedAt, filter: $filter) { nodes { "
      .. ISSUE .. " } } } }",
    { filter = filter, first = config.limit })

  local list = {}
  for _, node in ipairs(data.viewer.assignedIssues.nodes or {}) do
    list[#list + 1] = issue_from(node)
  end
  return list
end

--- One issue, by its identifier, such as "ENG-123".
function M.issue(id)
  local data = request("query($id: String!) { issue(id: $id) { " .. ISSUE .. " } }", { id = id })
  if not data.issue then fail("there is no issue " .. id) end
  return issue_from(data.issue)
end

local NOT_STARTED = { triage = true, backlog = true, unstarted = true }

--- Moves an issue that has not been started to its team's first started
--- state, which is In Progress unless the team renamed it. An issue that is
--- already started, done or canceled is left alone.
--- Returns the name of the state the issue is in, and whether it moved.
function M.start(id)
  local data = request(
    'query($id: String!) { issue(id: $id) { id state { name type } team { states(filter: { type: { eq: "started" } }) { nodes { id name position } } } } }',
    { id = id })
  local issue = data.issue
  if not issue then fail("there is no issue " .. id) end
  if not NOT_STARTED[issue.state.type] then return issue.state.name, false end

  local first
  for _, state in ipairs(issue.team.states.nodes or {}) do
    if not first or state.position < first.position then first = state end
  end
  if not first then fail(id .. " has no started state to move to") end

  local moved = request(
    "mutation($id: String!, $state: String!) { issueUpdate(id: $id, input: { stateId: $state }) { success } }",
    { id = issue.id, state = first.id })
  if not (moved.issueUpdate and moved.issueUpdate.success) then
    fail(id .. " could not be moved to " .. first.name)
  end
  return first.name, true
end

---------------------------------------------------------------------------
-- A window for an issue
---------------------------------------------------------------------------

local function expand(path)
  if path:sub(1, 1) == "~" then return (os.getenv("HOME") or "") .. path:sub(2) end
  return path
end

-- One shell argument, whatever the text contains.
local function quote(text)
  return "'" .. tostring(text):gsub("'", "'\\''") .. "'"
end

-- The text to type into the issue's window. In a string, {id}, {title},
-- {branch} and {url} stand for the issue's values, already quoted for the
-- shell. A function is given the issue and returns the text itself.
local function command_for(issue)
  local command = config.command
  if type(command) == "function" then
    command = command(issue)
  elseif type(command) == "string" then
    command = command:gsub("{(%a+)}", function(name)
      local value = ({ id = issue.id, title = issue.title, branch = issue.branch, url = issue.url })[name]
      if value then return quote(value) end
    end)
  end
  if type(command) ~= "string" or command == "" then return nil end
  return (command:gsub("\n*$", "")) .. "\n"
end

--- Opens a window named after the issue, in `dir`, and runs `command` in it.
function M.open(issue, ctx)
  local options = { initial_input = command_for(issue) }
  if config.dir then options.cwd = expand(config.dir) end

  local window, err = rex.session.new_window{
    session_id = ctx and ctx.session_id,
    window_label = issue.id,
    layout = rex.layout.block{ flavor = SHELL, options = options },
  }
  if err ~= nil then fail("could not open a window for " .. issue.id .. ". " .. tostring(err)) end
  return window
end

-- Opens a link in the default browser.
local function browse(url)
  if not url:match("^https://") then fail("that issue has no link") end
  for _, opener in ipairs({ "open", "xdg-open" }) do
    local r = rex.exec({ opener, url }, { timeout = 10 })
    if r and r.ok then return end
  end
  fail("could not open " .. url)
end

---------------------------------------------------------------------------
-- The command palette
---------------------------------------------------------------------------

local function second_line(issue)
  local parts = { issue.state }
  if issue.priority ~= "" and issue.priority ~= "No priority" then parts[#parts + 1] = issue.priority end
  if issue.updated ~= "" then parts[#parts + 1] = issue.updated end
  return table.concat(parts, " · ")
end

-- Shows your issues and returns the ones chosen, or nil if you backed out.
local function choose(title, multiple)
  local issues = M.issues()
  if #issues == 0 then
    fail("you have no issues to show" .. (config.team and (" in " .. config.team) or ""))
  end

  local items, by_id = {}, {}
  for _, issue in ipairs(issues) do
    by_id[issue.id] = issue
    items[#items + 1] = {
      id = issue.id,
      title = issue.id .. " · " .. issue.title,
      subtitle = second_line(issue),
      icon = "tag",
    }
  end

  local picked, why = rex.ui.pick{ title = title, items = items, multiple = multiple }
  if picked == nil then
    if why and why ~= "cancelled" then fail("the list could not be shown (" .. tostring(why) .. ")") end
    return nil
  end
  if type(picked) ~= "table" then picked = { picked } end

  local chosen = {}
  for _, id in ipairs(picked) do
    if by_id[id] then chosen[#chosen + 1] = by_id[id] end
  end
  -- Confirming with nothing ticked is the same as backing out.
  if #chosen == 0 then return nil end
  return chosen
end

local function define_actions()
  rex.action{
    name        = "linear_start",
    title       = "Linear: Start an Issue",
    description = "Pick from your issues. Each one moves to In Progress and gets its own window.",
    category    = "Linear",
    keywords    = "linear issue ticket task",
    args        = { id = "string?" },
    run         = function(ctx, args)
      local chosen
      if args.id then
        chosen = { M.issue(args.id) }
      else
        chosen = choose("Start a Linear issue", true)
      end
      if not chosen then return end

      local started = {}
      for _, issue in ipairs(chosen) do
        if config.start then issue.state = M.start(issue.id) end
        if config.on_pick then config.on_pick(issue, ctx) else M.open(issue, ctx) end
        started[#started + 1] = issue.id
      end
      return { started = started }
    end,
  }

  rex.action{
    name        = "linear_open",
    title       = "Linear: Open an Issue in the Browser",
    description = "Pick one of your issues and open it on linear.app.",
    category    = "Linear",
    keywords    = "linear issue ticket browser",
    args        = { id = "string?" },
    run         = function(ctx, args)
      local issue
      if args.id then
        issue = M.issue(args.id)
      else
        issue = (choose("Open a Linear issue", false) or {})[1]
      end
      if not issue then return end

      browse(issue.url)
      return { opened = issue.id }
    end,
  }
end

function M.setup(opts)
  for name, value in pairs(opts or {}) do
    if config[name] == nil then
      rex.log("warn", "linear: there is no option named " .. tostring(name))
    else
      config[name] = value
    end
  end

  if type(config.states) ~= "table" or #config.states == 0 then
    error("linear: states must be a list such as { \"unstarted\", \"started\" }", 0)
  end
  if config.key_command and type(config.key_command) ~= "table" then
    error("linear: key_command must be a list such as { \"pass\", \"show\", \"linear\" }", 0)
  end

  define_actions()
  if config.bind then rex.bind(config.bind, "linear_start") end
end

return M
