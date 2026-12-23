-- Minipack init (standard variant, BOM on purpose): loads the pack like Emerald does.
INIT_MODULE = ...
Tracker.AllowDeferredLogicUpdate = true
Tracker:AddItems("items/items.json")
Tracker:AddLocations("locations/locations.json")
Tracker:AddLocations("locations/map.json")
Tracker:AddMaps("maps/maps.json")
Tracker:AddLayouts("layouts/tracker.json")
LOADED = {
  logic = ScriptHost:LoadScript("scripts/logic.lua"),
  missing = ScriptHost:LoadScript("scripts/missing.lua"),
  broken = ScriptHost:LoadScript("scripts/broken.lua"),
}
-- Swaps a layout at runtime, like Platinum and Celeste do.
ScriptHost:AddWatchForCode("sword watch", "sword", function() Tracker:AddLayouts("layouts/swap.json") end)
return "variant"
