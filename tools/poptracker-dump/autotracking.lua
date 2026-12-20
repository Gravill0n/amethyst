-- PopTracker user override for the Pokemon Emerald AP pack 2.1.1 (uid ap_emerald).
-- Install as ~/PopTracker/user-override/ap_emerald/scripts/autotracking.lua (see docs/m0-fixtures.md).
--
-- The first block is the pack's own scripts/autotracking.lua, unchanged:
--   Archipelago-Emerald-AP-Tracker, MIT License, Copyright (c) 2024 seto10987
AUTOTRACKER_ENABLE_DEBUG_LOGGING = true and ENABLE_DEBUG_LOG
AUTOTRACKER_ENABLE_DEBUG_LOGGING_AP = true and AUTOTRACKER_ENABLE_DEBUG_LOGGING

ScriptHost:LoadScript("scripts/autotracking/archipelago.lua")

-- Amethyst M0 dump block (our code). Once AP events have been quiet for
-- DUMP_IDLE_SECONDS, prints exactly one line:
--   AMETHYST_DUMP {"_VERSION":..,"PlayerNumber":..,"sections":{"@code":{"level":n,"available":n}|null,..}}
-- for every unique "@" code in LOCATION_MAPPING (null = FindObjectForCode found nothing).
-- APIs used (PopTracker doc/PACKS.md, doc/AUTOTRACKING.md @ v0.35.4):
--   ScriptHost:AddOnFrameHandler(name, cb(elapsed_seconds))  since 0.25.9
--   Archipelago:Add{Clear,Item,Location,Retrieved,SetReply}Handler, Archipelago.PlayerNumber
--   LocationSection.AccessibilityLevel / .AvailableChestCount
-- print() goes to stdout and flushes per line (Lua 5.4 lua_writeline).
local DUMP_IDLE_SECONDS = 3
local idle, pending = 0, false

local function json_str(s)
    return '"' .. s:gsub('[%c"\\]', function(c)
        return string.format("\\u%04x", c:byte())
    end) .. '"'
end

local function dump()
    local codes, seen = {}, {}
    for _, list in pairs(LOCATION_MAPPING) do
        for _, code in ipairs(list) do
            if code:sub(1, 1) == "@" and not seen[code] then
                seen[code] = true
                codes[#codes + 1] = code
            end
        end
    end
    table.sort(codes)
    local parts = {}
    for i, code in ipairs(codes) do
        local s = Tracker:FindObjectForCode(code)
        local v = s and string.format('{"level":%d,"available":%d}', s.AccessibilityLevel, s.AvailableChestCount)
            or "null"
        parts[i] = json_str(code) .. ":" .. v
    end
    print(string.format('AMETHYST_DUMP {"_VERSION":%s,"PlayerNumber":%d,"sections":{%s}}',
        json_str(_VERSION), Archipelago.PlayerNumber, table.concat(parts, ",")))
end

local function touch() idle, pending = 0, true end

Archipelago:AddClearHandler("amethyst dump clear", touch)
Archipelago:AddItemHandler("amethyst dump item", touch)
Archipelago:AddLocationHandler("amethyst dump location", touch)
Archipelago:AddRetrievedHandler("amethyst dump retrieved", touch)
Archipelago:AddSetReplyHandler("amethyst dump setreply", touch)

ScriptHost:AddOnFrameHandler("amethyst dump", function(elapsed)
    if not pending then return end
    idle = idle + elapsed
    if idle >= DUMP_IDLE_SECONDS then
        pending = false
        dump()
    end
end)
