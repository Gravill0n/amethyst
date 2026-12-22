-- Reports what RunScriptAsync's child state sees; changes its arg to show it is a copy.
local seen = {
  module = ...,
  arg = arg,
  io = io ~= nil, os = os ~= nil, debug = debug ~= nil, load = load ~= nil,
  Tracker = Tracker ~= nil, Archipelago = Archipelago ~= nil,
  LoadScript = ScriptHost.LoadScript ~= nil,
  required = require("async.levels").normal,
}
ScriptHost:AsyncProgress("first")
ScriptHost:AsyncProgress({ n = 2 })
if arg and arg.list then arg.list[1] = "changed" end
return seen
