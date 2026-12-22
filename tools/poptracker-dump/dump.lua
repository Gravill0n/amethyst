
-- Amethyst dump block (our code), appended to a pack's last-loaded script by
-- make-override.sh (see docs/m2-fixtures.md). Pack-agnostic: it only reads LOCATION_MAPPING.
-- Once AP events and item changes have been quiet for DUMP_IDLE_SECONDS, prints one line:
--   AMETHYST_DUMP {"_VERSION":..,"PlayerNumber":..,"sections":{"@code":{"level":n,"available":n}|null,..}}
-- for every unique "@" code in LOCATION_MAPPING (null = FindObjectForCode found nothing).
-- With the `amethyst-dev ui-codes` chunk loaded before it (docs/m3-fixtures.md), it then prints
--   AMETHYST_UI {"sections":{id:{"level":n,"available":n,"count":n,"highlight":n}|null,..},
--                "locations":{id:level|null,..}}
-- for every ID of AMETHYST_UI_SECTIONS / AMETHYST_UI_LOCATIONS, via FindObjectForCode("@"..id)
-- (null: nothing found, or no section for a section ID), and, when the patched PopTracker's
-- AmethystPins global exists (docs/m3-fixtures.md), AMETHYST_PINS <its JSON>.
-- A mapping value is a list of codes (Emerald, Platinum) or a single code string (Celeste).
-- APIs used (PopTracker doc/PACKS.md, doc/AUTOTRACKING.md @ v0.35.4):
--   ScriptHost:AddOnFrameHandler(name, cb(elapsed_seconds))  since 0.25.9
--   ScriptHost:AddWatchForCode(name, "*", cb)  since 0.25.5 (catches RunScriptAsync results
--     that toggle items after the last AP message, e.g. Celeste's access trigger)
--   Archipelago:Add{Clear,Item,Location,Retrieved,SetReply}Handler, Archipelago.PlayerNumber
--   LocationSection.AccessibilityLevel / .AvailableChestCount / .ChestCount / .Highlight,
--   Location.AccessibilityLevel (src/core/locationsection.cpp:213-260, location.cpp:15-30)
-- print() goes to stdout and flushes per line (lua_writeline). PopTracker 0.35.4 runs Lua 5.3.
local AMETHYST_DUMP_IDLE_SECONDS = 3
local amethyst_idle, amethyst_pending = 0, false

local function amethyst_json_str(s)
    return '"' .. s:gsub('[%c"\\]', function(c)
        return string.format("\\u%04x", c:byte())
    end) .. '"'
end

local function amethyst_dump()
    local codes, seen = {}, {}
    local function add(code)
        if type(code) == "string" and code:sub(1, 1) == "@" and not seen[code] then
            seen[code] = true
            codes[#codes + 1] = code
        end
    end
    for _, v in pairs(LOCATION_MAPPING) do
        if type(v) == "table" then
            for _, code in ipairs(v) do add(code) end
        else
            add(v)
        end
    end
    table.sort(codes)
    local parts = {}
    for i, code in ipairs(codes) do
        local s = Tracker:FindObjectForCode(code)
        local v = s and string.format('{"level":%d,"available":%d}', s.AccessibilityLevel, s.AvailableChestCount)
            or "null"
        parts[i] = amethyst_json_str(code) .. ":" .. v
    end
    print(string.format('AMETHYST_DUMP {"_VERSION":%s,"PlayerNumber":%d,"sections":{%s}}',
        amethyst_json_str(_VERSION), Archipelago.PlayerNumber, table.concat(parts, ",")))
end

local function amethyst_dump_ui()
    if type(AMETHYST_UI_SECTIONS) ~= "table" then return end
    local secs, locs = {}, {}
    for i, id in ipairs(AMETHYST_UI_SECTIONS) do
        local s = Tracker:FindObjectForCode("@" .. id)
        -- a section ID may find a location (no ChestCount): not a section
        local v = s and type(s.ChestCount) == "number"
            and string.format('{"level":%d,"available":%d,"count":%d,"highlight":%d}',
                s.AccessibilityLevel, s.AvailableChestCount, s.ChestCount, s.Highlight)
            or "null"
        secs[i] = amethyst_json_str(id) .. ":" .. v
    end
    for i, id in ipairs(AMETHYST_UI_LOCATIONS) do
        local l = Tracker:FindObjectForCode("@" .. id)
        local v = l and type(l.AccessibilityLevel) == "number"
            and string.format("%d", l.AccessibilityLevel) or "null"
        locs[i] = amethyst_json_str(id) .. ":" .. v
    end
    print(string.format('AMETHYST_UI {"sections":{%s},"locations":{%s}}',
        table.concat(secs, ","), table.concat(locs, ",")))
    if AmethystPins then print("AMETHYST_PINS " .. AmethystPins()) end
end

local function amethyst_touch() amethyst_idle, amethyst_pending = 0, true end

Archipelago:AddClearHandler("amethyst dump clear", amethyst_touch)
Archipelago:AddItemHandler("amethyst dump item", amethyst_touch)
Archipelago:AddLocationHandler("amethyst dump location", amethyst_touch)
Archipelago:AddRetrievedHandler("amethyst dump retrieved", amethyst_touch)
Archipelago:AddSetReplyHandler("amethyst dump setreply", amethyst_touch)
ScriptHost:AddWatchForCode("amethyst dump watch", "*", amethyst_touch)

ScriptHost:AddOnFrameHandler("amethyst dump", function(elapsed)
    if not amethyst_pending then return end
    amethyst_idle = amethyst_idle + elapsed
    if amethyst_idle >= AMETHYST_DUMP_IDLE_SECONDS then
        amethyst_pending = false
        amethyst_dump()
        amethyst_dump_ui()
    end
end)
