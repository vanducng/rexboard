local function emit(line)
  line.v = 1
  print(rex.json.encode(line))
end

local function ids(t)
  local out = {}
  for i, v in ipairs(t or {}) do out[i] = v end
  if #out > 0 then return out end
end

local block_events = {
  program_status_changed = function(ev)
    return { type = "status", record_id = ev.id, record = ev.record }
  end,
  program_status_removed = function(ev)
    return { type = "status_removed", ids = ids(ev.ids), reason = ev.reason }
  end,
  title_changed = function(ev)
    return { type = "title", title = ev.title }
  end,
  process_changed = function(ev)
    if ev.foreground then
      return { type = "process", name = ev.foreground.name, argv0 = ev.foreground.argv0, cwd = ev.foreground.cwd, pid = ev.foreground.pid }
    end
  end,
  child_exited = function(ev)
    return { type = "child_exited", exit_code = ev.exit_code }
  end,
}

rex.on("block_event", function(_, ev)
  local shape = block_events[ev.name]
  local line = shape and shape(ev)
  if line then
    line.session_id, line.block_id = ev.session_id, ev.block_id
    emit(line)
  end
end)

-- Every terminal block the board has a row for, with the session and window it was announced in.
local placed = {}

local function terminal_blocks(session_id)
  local listed = rex.call("session.list_blocks", { session_id = session_id }) or {}
  local out = {}
  for _, b in ipairs(listed.blocks or {}) do
    if b.creator_name == term then out[#out + 1] = b end
  end
  return out
end

-- Rex sends block_created before it places the block, and no event of its own when a block moves
-- to another window or is detached; each changes the session view. So the session's blocks are
-- compared with what was announced: a block newly placed is announced, one in another window is
-- moved, and one no longer placed leaves the board and is announced again once it is placed.
-- A renamed pane sends nothing else either, so a placed block's label is compared the same way.
local function reconcile(session_id)
  for _, b in ipairs(terminal_blocks(session_id)) do
    local id, at = b.block_id, placed[b.block_id]
    if b.placement ~= "placed" then
      if at then
        placed[id] = nil
        emit({ type = "block_closed", session_id = session_id, block_id = id })
      end
    elseif not at then
      placed[id] = { session = session_id, window = b.window_id, label = b.label }
      emit({ type = "block_created", session_id = session_id, window_id = b.window_id,
        block = block(rex, session_id, b) })
    else
      if at.window ~= b.window_id then
        at.window = b.window_id
        emit({ type = "block_moved", session_id = session_id, block_id = id, window_id = b.window_id })
      end
      if (at.label or "") ~= (b.label or "") then
        at.label = b.label
        emit({ type = "label", kind = "block", session_id = session_id, id = id, label = b.label })
      end
    end
  end
end

rex.on("block_created", function(_, ev) reconcile(ev.session_id) end)
rex.on("session_view_changed", function(_, ev) reconcile(ev.session_id) end)

rex.on("block_closed", function(_, ev)
  placed[ev.block_id] = nil
  emit({ type = "block_closed", session_id = ev.session_id, block_id = ev.block_id })
end)
rex.on("window_created", function(_, ev)
  emit({ type = "window_created", session_id = ev.session_id, window_id = ev.window_id, label = ev.label })
end)
rex.on("window_closed", function(_, ev)
  -- A block moved out of this window is announced first, or the board would drop it with the window.
  reconcile(ev.session_id)
  emit({ type = "window_closed", session_id = ev.session_id, window_id = ev.window_id })
end)
rex.on("session_label_changed", function(_, ev)
  emit({ type = "label", kind = "session", session_id = ev.session_id, id = ev.session_id, label = ev.label })
end)
rex.on("window_label_changed", function(_, ev)
  emit({ type = "label", kind = "window", session_id = ev.session_id, id = ev.window_id, label = ev.label })
end)
rex.on("active_window_changed", function(_, ev)
  emit({ type = "active_window", session_id = ev.session_id, window_id = ev.window_id })
end)
rex.on("session_created", function(_, ev)
  if ev.session then emit({ type = "session_created", session = session_entry(rex, ev.session, placed) }) end
end)
rex.on("session_destroyed", function(_, ev)
  for id, at in pairs(placed) do
    if at.session == ev.session_id then placed[id] = nil end
  end
  emit({ type = "session_destroyed", session_id = ev.session_id })
end)
rex.every(30, function() emit({ type = "tick" }) end)

local snap = snapshot(rex, placed)
local version = rex.call("server.version")
snap.type, snap.rex_version = "snapshot", version and version.rex_version
emit(snap)
