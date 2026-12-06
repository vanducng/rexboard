-- Answer mode's read of one pane, after tail.lua: the tail as the card reads it, plus `vt`, the
-- last few KB of the same pane with their styles, from which answer mode tells a typed draft from
-- a dim placeholder.
local t = tail(rex.args)
if t.ok then
  local v = tail({ session_id = rex.args.session_id, block_id = rex.args.block_id, max_bytes = 4096, format = "vt" })
  t.vt = v.ok and v.text or nil
end
return t
