-- Runs src/lua/tail.lua (and read.lua, for "read") against a stand-in for a Rex server: a pane of
-- 3000 rows whose last 30 are the live screen. A "new" server describes `format` with an `area`
-- argument and the `input` method; an "old" one does not, and refuses `area` as Rex's schema
-- would.
-- Usage: lua screen-harness.lua <src/lua dir> <new|old> <tail|read> <screen|plain> <max_bytes>
-- Prints "<ok> <calls> <rows> <first row> <last row> <cut>" separated by tabs; <calls> lists the
-- calls the script made, each format as format[+area]:<format>.
local dir, server, script, flag, budget = arg[1], arg[2], arg[3], arg[4], tonumber(arg[5])
dofile(dir .. "/tail.lua")
if script == "read" then
  local file = assert(io.open(dir .. "/read.lua"))
  local source = file:read("*a")
  file:close()
  script = assert(load(source, "read"))
end

local rows = {}
for n = 1, 3000 do rows[n] = string.format("row%04d", n) end
local function text(from, vt)
  local out = {}
  for n = from, #rows do out[#out + 1] = (vt and "\27[1m" or "") .. rows[n] .. "\n" end
  return table.concat(out)
end

local calls, blobs = {}, {}
rex = {
  args = { session_id = "s", block_id = "b", max_bytes = budget, screen = flag == "screen" or nil },
  call = function(method)
    if method == "session.describe_block" then
      calls[#calls + 1] = "describe"
      if server == "old" then return { api = { methods = { format = { input_schema = { properties = {} } } } } } end
      return {
        api = { methods = { input = {}, format = { input_schema = { properties = { area = {} } } } } },
      }
    end
    return {}
  end,
  block = {
    call = function(_, method, a)
      if method == "format" then
        calls[#calls + 1] = "format" .. (a.area and "+area" or "") .. ":" .. a.format
        if a.area and server == "old" then return nil, "bad_request: unknown argument area" end
        local body = text(a.area and #rows - 29 or 1, a.format == "vt")
        if #body <= a.max_bytes then return { content = body, total = #body, eof = true } end
        blobs[#blobs + 1] = body
        return { id = #blobs, total = #body, content = body:sub(1, a.max_bytes) }
      end
      calls[#calls + 1] = method
      local body = blobs[a.id]
      local stop = math.min(#body, a.offset + a.max_bytes)
      return { data = body:sub(a.offset + 1, stop), eof = stop >= #body }
    end,
  },
}

local got = script == "tail" and tail(rex.args) or script()
local lines = {}
for line in (got.text or ""):gmatch("[^\n]+") do lines[#lines + 1] = line end
print(table.concat({
  tostring(got.ok),
  table.concat(calls, ","),
  #lines,
  (lines[1] or ""):gsub("\27%[1m", ""),
  (lines[#lines] or ""):gsub("\27%[1m", ""),
  tostring(got.cut),
}, "\t"))
