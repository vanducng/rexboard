local function on(host, api)
  local ok, snap = pcall(snapshot, api)
  if not ok then return { host = host, error = tostring(snap) } end
  snap.host = host
  return snap
end

local want = rex.args and rex.args.host
local skip = {}
for _, label in ipairs(rex.args and rex.args.exclude or {}) do skip[label] = true end
local hosts = {}
if not want or want == "local" then hosts[#hosts + 1] = on("local", rex) end
local local_listed
for _, label in ipairs(rex.servers()) do
  if label == "local" then
    local_listed = not skip[label]
  elseif (not want or want == label) and not skip[label] then
    hosts[#hosts + 1] = on(label, rex.server(label))
  end
end
local version = rex.call("server.version")
return { hosts = hosts, rex_version = version and version.rex_version, local_listed = local_listed }
