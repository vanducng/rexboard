local mine = rex.call("server.status")
local theirs = rex.server(rex.args.name).call("server.status")
local id = mine and mine.instance_id
return { same = id ~= nil and theirs ~= nil and theirs.instance_id == id }
