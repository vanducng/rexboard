-- Runs src/lua/app.lua and jump.lua, as rexboard joins them, against a stand-in for Rex's Lua API.
-- Usage: lua jump-harness.lua <src/lua dir> <scenario>
-- Prints "ok performed=ID:answer,..." when the app was asked to select the session and one
-- connection did, else "code=CODE labels=A,B" for the app.lua errors, or "step=STEP error=TEXT".
-- An answer is ok, declined (the connection has no window), or timeout.
local dir, scenario = arg[1], arg[2]

local DECLINE =
  'stream response "control-1" failed: Rex has no window to act in. (status=400 code=not_supported)'
local TIMEOUT =
  'stream response "control-2" failed: "desk" did not answer within 5s (status=504 code=timeout)'

local function app(id, label, transport, node, version)
  return {
    client_id = id,
    info = { kind = "app", name = "Rex", label = label, version = version or "1.0.0" },
    principal = { transport = transport, node = node },
  }
end

local cli = {
  client_id = "client:cli",
  info = { kind = "cli", name = "rex", version = "1.0.0" },
  principal = { transport = "unix" },
}

-- What each connection answers to session.select; the rest say ok.
local answers = {}

local function remote(list, extra)
  return { host = "mini", list = list, answers = answers, args = extra or {} }
end

local scenarios = {
  -- Rex for Mac opens two connections to a server and only one of them has the window.
  ["remote-first-has-no-window"] = function()
    answers["client:r1"] = DECLINE
    return remote({
      cli,
      app("client:other", "laptop", "tailscale", "laptop"),
      app("client:r1", "desk", "tailscale", "desk"),
      app("client:r2", "desk", "tailscale", "desk"),
    })
  end,
  ["remote-first-has-the-window"] = function()
    return remote({
      app("client:r1", "desk", "tailscale", "desk"),
      app("client:r2", "desk", "tailscale", "desk"),
    })
  end,
  ["remote-none-has-a-window"] = function()
    answers["client:r1"] = DECLINE
    answers["client:r2"] = DECLINE
    return remote({
      app("client:r1", "desk", "tailscale", "desk"),
      app("client:r2", "desk", "tailscale", "desk"),
    })
  end,
  ["remote-first-times-out"] = function()
    answers["client:r1"] = TIMEOUT
    return remote({
      app("client:r1", "desk", "tailscale", "desk"),
      app("client:r2", "desk", "tailscale", "desk"),
    })
  end,
  ["remote-no-app-from-this-node"] = function()
    return remote({ app("client:other", "laptop", "tailscale", "laptop") })
  end,
  ["local-two-connections-one-window"] = function()
    answers["client:l2"] = DECLINE
    return {
      host = "local",
      list = {
        cli,
        app("client:l1", "desk", "unix"),
        app("client:l2", "desk", "unix"),
        app("client:far", "mini", "tailscale", "mini"),
      },
      answers = answers,
      args = {},
    }
  end,
  ["local-window-connection-last"] = function()
    answers["client:l1"] = DECLINE
    return {
      host = "local",
      list = { app("client:l1", "desk", "unix"), app("client:l2", "desk", "unix") },
      answers = answers,
      args = {},
    }
  end,
  ["local-one-app"] = function()
    return { host = "local", list = { app("client:l1", "desk", "unix") }, answers = answers, args = {} }
  end,
  ["local-two-different-apps"] = function()
    return {
      host = "local",
      list = { app("client:l1", "desk", "unix"), app("client:l2", "spare", "unix") },
      answers = answers,
      args = {},
    }
  end,
  ["local-two-versions"] = function()
    return {
      host = "local",
      list = {
        app("client:l1", "desk", "unix", nil, "1.0.0"),
        app("client:l2", "desk", "unix", nil, "1.1.0"),
      },
      answers = answers,
      args = {},
    }
  end,
  ["local-named-by-label"] = function()
    answers["client:l1"] = DECLINE
    return {
      host = "local",
      list = {
        app("client:l1", "desk", "unix"),
        app("client:l2", "desk", "unix"),
        app("client:l3", "spare", "unix"),
      },
      answers = answers,
      args = { app_client = "desk" },
    }
  end,
  -- A label names this Mac's app only: another machine's app of the same label is never asked.
  ["local-named-label-on-another-machine"] = function()
    answers["client:l1"] = DECLINE
    return {
      host = "local",
      list = { app("client:l1", "desk", "unix"), app("client:far", "desk", "tailscale", "far") },
      answers = answers,
      args = { app_client = "desk" },
    }
  end,
  ["local-named-by-id"] = function()
    return {
      host = "local",
      list = { app("client:l1", "desk", "unix"), app("client:l2", "desk", "unix") },
      answers = answers,
      args = { app_client = "client:l2" },
    }
  end,
  -- Only another machine's app is connected, and a label is given: nothing a label can name.
  ["local-named-label-with-only-remote-apps"] = function()
    return {
      host = "local",
      list = { app("client:far", "mini", "tailscale", "mini") },
      answers = answers,
      args = { app_client = "mini" },
    }
  end,
  -- A label that matches nothing offers the labels of this machine's apps, not another's.
  ["local-unknown-label-among-remote-apps"] = function()
    return {
      host = "local",
      list = { app("client:l1", "desk", "unix"), app("client:far", "mini", "tailscale", "mini") },
      answers = answers,
      args = { app_client = "other" },
    }
  end,
  -- A server reached over an ssh -L forwarded socket answers whoami with no node.
  ["remote-ssh-named-app"] = function()
    return {
      host = "mini",
      whoami = { principal = { transport = "unix" } },
      list = { cli, app("client:ssh1", "MacBookPro", "unix") },
      answers = answers,
      args = { app_client = "MacBookPro" },
    }
  end,
  ["remote-ssh-named-app-by-id"] = function()
    return {
      host = "mini",
      whoami = { principal = { transport = "unix" } },
      list = { cli, app("client:ssh1", "MacBookPro", "unix") },
      answers = answers,
      args = { app_client = "client:ssh1" },
    }
  end,
  ["remote-ssh-without-a-named-app"] = function()
    return {
      host = "mini",
      whoami = { principal = { transport = "unix" } },
      list = { cli, app("client:ssh1", "MacBookPro", "unix") },
      answers = answers,
      args = {},
    }
  end,
  ["remote-ssh-unknown-label"] = function()
    return {
      host = "mini",
      whoami = { principal = { transport = "unix" } },
      list = { cli, app("client:ssh1", "MacBookPro", "unix") },
      answers = answers,
      args = { app_client = "nope" },
    }
  end,
  -- A label on a connection from another machine's node is never this machine's app.
  ["remote-ssh-label-only-on-another-node"] = function()
    return {
      host = "mini",
      whoami = { principal = { transport = "unix" } },
      list = { cli, app("client:far", "MacBookPro", "tailscale", "laptop") },
      answers = answers,
      args = { app_client = "MacBookPro" },
    }
  end,
  -- A whoami that fails is not a host without a node: the jump must not fall back, or a timeout
  -- on a Tailscale host would switch whichever unix app carries the label.
  ["remote-whoami-fails-with-a-named-app"] = function()
    return {
      host = "mini",
      whoami_err = "deadline exceeded (code=timeout)",
      list = {
        cli,
        app("client:mine", "desk-app", "tailscale", "desk"),
        app("client:minis-own", "MacBookPro", "unix"),
      },
      answers = answers,
      args = { app_client = "MacBookPro" },
    }
  end,
  -- A host with a node keeps the node path even when `client` is set.
  ["remote-node-wins-over-named-app"] = function()
    return {
      host = "mini",
      list = { cli, app("client:mine", "desk-app", "tailscale", "desk"), app("client:ssh1", "MacBookPro", "unix") },
      answers = answers,
      args = { app_client = "MacBookPro" },
    }
  end,
  ["local-only-remote-apps"] = function()
    return {
      host = "local",
      list = { app("client:far", "mini", "tailscale", "mini") },
      answers = answers,
      args = {},
    }
  end,
}

local scene = assert(scenarios[scenario], "no scenario " .. tostring(scenario))()

local performed = {}
local function call(method, args)
  if method == "server.whoami" then
    if scene.whoami_err then return nil, scene.whoami_err end
    return scene.whoami or { principal = { node = "desk" } }
  end
  if method == "client.list" then return { clients = scene.list } end
  if method == "client.perform" then
    local answer = scene.answers[args.client_id]
    local tag = "ok"
    if answer == DECLINE then tag = "declined" elseif answer == TIMEOUT then tag = "timeout" end
    performed[#performed + 1] = args.client_id:gsub("^client:", "") .. ":" .. tag
    if answer then return nil, answer end
    return { performed_by = args.client_id }
  end
  return {}
end

rex = {
  args = {
    host = scene.host,
    session_id = "session:api",
    window_id = "window:api",
    block_id = "block:seat-a",
    select_ms = 5000,
  },
  call = call,
  server = function() return { call = call } end,
}
for key, value in pairs(scene.args) do rex.args[key] = value end

local source = ""
for _, name in ipairs({ "app.lua", "jump.lua" }) do
  local file = assert(io.open(dir .. "/" .. name))
  source = source .. file:read("*a") .. "\n"
  file:close()
end
local result = assert(load(source, "jump"))()

local tried = table.concat(performed, ",")
if result.ok then
  print("ok performed=" .. tried)
elseif result.code then
  local out = "code=" .. result.code
  if result.labels then out = out .. " labels=" .. table.concat(result.labels, ",") end
  if result.apps then out = out .. " apps=" .. table.concat(result.apps, ",") end
  if tried ~= "" then out = out .. " performed=" .. tried end
  if result.error then out = out .. " error=" .. result.error end
  if result.host then out = out .. " host=" .. result.host end
  print(out)
else
  print("step=" .. tostring(result.step) .. " performed=" .. tried .. " error=" .. tostring(result.error))
end
