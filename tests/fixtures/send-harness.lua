-- Runs src/lua/send.lua against a stand-in for Rex's Lua API, for one pane in front.
-- Usage: lua send-harness.lua <src/lua dir> <front> <title seen> [old|new [fail]]
-- HELD_TITLE is the title the board holds, "seat-a" when unset.
-- <front> is "tmux", "wrapper" (OpenRig's /bin/sh -c wrapper around an attached tmux client, pid
-- 310) or "shell". The server is "old" (the default) or "new", which offers the `input` method;
-- with "fail" that method refuses. Prints "sent <calls> | screen=<what the re-read asked for>"
-- when the pane got its input, "failed <step> <error>" when a call failed, else
-- "refused <code> <detail>".
local dir, front, seen, server, mode = arg[1], arg[2], arg[3], arg[4] or "old", arg[5]
dofile(dir .. "/tail.lua")

local foreground = ({
  tmux = { pid = 311, name = "tmux", argv0 = "tmux" },
  wrapper = { pid = 310, name = "bash", argv0 = "/bin/sh" },
  shell = { pid = 320, name = "zsh", argv0 = "-zsh" },
})[front]

local sent = {}
local asked
rex = {
  args = {
    session_id = "session:api",
    block_id = "block:seat-a",
    harness = { "claude", "codex", "pi" },
    harness_prefixes = {},
    dialog = { cursor = { "❯" }, input = { "❯" }, separators = { "." } },
    action = { text = "go on" },
    expect = {
      state = "idle",
      fingerprint = "\n❯ \n",
      title = os.getenv("HELD_TITLE") or "seat-a",
    },
  },
  call = function(method)
    if method == "block.event" then sent[#sent + 1] = method end
    if method == "session.describe_block" then
      local methods = { format = { input_schema = { properties = {} } } }
      if server == "new" then methods.input = {} end
      return { api = { methods = methods } }
    end
    return {}
  end,
  block = {
    call = function(_, method)
      if method == "program_status" then
        if seen == "ask-only" then
          return { records = { { id = "ask", state = "idle", msg = "decision" } } }
        end
        return { records = { { id = "ask", state = "blocked", msg = "decision" }, { id = "", state = "idle" } } }
      end
      if method == "process" then return { foreground = foreground } end
      if method == "title" then return { title = seen } end
      if method == "input" then
        if mode == "fail" then return nil, "bad_request" end
        sent[#sent + 1] = method
        return { bytes_written = 1 }
      end
    end,
  },
}
tail = function(a)
  asked = tostring(a.screen)
  return { ok = true, text = "\n❯ \n" }
end

local file = assert(io.open(dir .. "/send.lua"))
local source = file:read("*a")
file:close()
local result = assert(load(source, "send"))()
if result.ok and #sent > 0 then
  print("sent " .. table.concat(sent, ",") .. " | screen=" .. asked)
elseif result.step then
  print("failed " .. result.step .. " " .. result.error)
else
  print("refused " .. tostring(result.code) .. " " .. tostring(result.detail))
end
