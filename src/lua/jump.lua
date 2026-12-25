-- Lands the Rex app on one pane: focus the pane on the server that owns it, then ask the app to
-- select its session. Returns { ok = true }, or { ok = false, step, error } or { ok = false, code }.
-- Runs after app.lua, which defines `a`, `fail`, `apps_in`, `labels` and `local_app`.
local remote = a.host ~= "local"
local api = remote and rex.server(a.host) or rex

-- This machine's app as clients of a remote server: every app connection from this machine's node,
-- or, on a server this machine reaches without a Tailscale identity, the app `client` names.
local function remote_app()
  local me, err = api.call("server.whoami")
  local node = me and me.principal and me.principal.node
  if not node and (err or not a.app_client) then
    return nil, fail("server.whoami", err or ("no Tailscale identity on " .. a.host))
  end
  local list, lerr = api.call("client.list")
  if not list then return nil, fail("client.list", lerr) end
  local apps = apps_in(list)
  if not node then
    local unix, named = {}, {}
    for _, c in ipairs(apps) do
      -- A tailnet client belongs to another node, so it is never ours; a unix one may be this
      -- machine's app through the forward or the server's own app, which is why `client` picks.
      if c.principal and c.principal.transport == "unix" then
        unix[#unix + 1] = c
        if c.client_id == a.app_client then return { c } end
        if c.info and c.info.label == a.app_client then named[#named + 1] = c end
      end
    end
    if #named > 0 then return named end
    return nil, { ok = false, code = "no_client", host = a.host,
      error = "no Rex app client named " .. a.app_client .. " on " .. a.host,
      labels = labels(unix) }
  end
  local mine = {}
  for _, c in ipairs(apps) do
    if c.principal and c.principal.node == node then mine[#mine + 1] = c end
  end
  if #mine == 0 then return nil, { ok = false, code = "not_connected", host = a.host } end
  return mine
end

local conns, why
if remote then conns, why = remote_app() else conns, why = local_app() end
if not conns then return why end

-- focus_block acts only on a session this stream is attached to.
local _, aerr = api.call("session.attach", { session_id = a.session_id })
if aerr then return fail("session.attach", aerr) end
local _, ferr = api.call("session.focus_block", { session_id = a.session_id, block_id = a.block_id })
if ferr then return fail("session.focus_block", ferr) end

-- A connection without the window answers not_supported at once; the next one may have it. Any
-- other failure, a timeout included, stops here, so a slow app is never asked twice at once.
local function declined(err)
  return tostring(err):find("code=not_supported", 1, true) ~= nil
end

local last
for _, app in ipairs(conns) do
  local _, perr = api.call("client.perform", {
    client_id = app.client_id,
    action = "session.select",
    args = { session_id = a.session_id, window_id = a.window_id },
    origin = "api",
    -- Under rexboard's 10s limit on rex do, so an app that does not answer fails here with its
    -- own reason, and rexboard decides whether to ask again.
    timeout_ms = a.select_ms or 5000,
  })
  if not perr then return { ok = true } end
  if not declined(perr) then return fail("session.select", perr) end
  last = perr
end
return { ok = false, code = "no_window", step = "session.select", error = tostring(last) }
