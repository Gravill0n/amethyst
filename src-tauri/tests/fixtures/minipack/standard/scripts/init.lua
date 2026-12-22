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
ScriptHost:AddWatchForCode("sword watch", "sword", function() end)
return "variant"
