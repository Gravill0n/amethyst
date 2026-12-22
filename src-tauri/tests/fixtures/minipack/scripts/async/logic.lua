-- Celeste's pattern (scripts/logic/logic.lua): a "*" watch marks the cache stale, the rule
-- function starts the generator and returns the previous result meanwhile; the callback
-- stores the new result and toggles a trigger item so logic is evaluated again.
Tracker:AddItems("items/async.json")
Tracker:AddLocations("locations/async.json")

local stale = true
local reachable = {}
GENERATE_CALLS = 0
CALLBACKS = 0
CALLBACK_DURING_EVAL = false

ScriptHost:AddWatchForCode("invalidate", "*", function(code)
  if code ~= "async_trigger" then stale = true end
end)

function CanAccess(name)
  if stale then
    stale = false
    GENERATE_CALLS = GENERATE_CALLS + 1
    local before = CALLBACKS
    ScriptHost:RunScriptAsync("scripts/async/generate.lua", {
      counts = { sword = Tracker:ProviderCountForCode("sword") },
    }, function(res)
      CALLBACKS = CALLBACKS + 1
      reachable = res
      Tracker:FindObjectForCode("async_trigger").Active = false
      Tracker:FindObjectForCode("async_trigger").Active = true
    end)
    if CALLBACKS ~= before then CALLBACK_DURING_EVAL = true end
  end
  return reachable[name]
end
