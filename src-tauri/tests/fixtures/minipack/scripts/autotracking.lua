-- Minipack AP handlers (loaded by tests, not by init): each handler appends a line to LOG.
LOG = {}
ITEM_CODES = { [100] = "sword", [101] = "glove1" }

local function log(...)
  local parts = {}
  for i = 1, select("#", ...) do
    local v = select(i, ...)
    parts[#parts + 1] = type(v) == "number" and math.type(v) .. ":" .. tostring(v) or tostring(v)
  end
  LOG[#LOG + 1] = table.concat(parts, " ")
end

Archipelago:AddClearHandler("clear", function(slot_data)
  Tracker.BulkUpdate = true
  Tracker:FindObjectForCode("sword").Active = false
  log("clear", slot_data.goal, slot_data.list[1], slot_data.list[2], slot_data.list[3], slot_data.list[4], slot_data.ratio)
  if slot_data.fail then
    error("clear failed on purpose")
  end
  GOT = { Archipelago:SetNotify({ "k" }), Archipelago:Get({ "k" }) }
  Tracker.BulkUpdate = false
end)
Archipelago:AddItemHandler("item", function(index, id, name, player)
  log("item", index, id, name, player)
  local code = ITEM_CODES[id]
  if code then
    Tracker:FindObjectForCode(code).Active = true
  end
end)
Archipelago:AddItemHandler("item throws", function(index)
  error("item handler failed on purpose")
end)
Archipelago:AddItemHandler("item after", function(index)
  log("after", index)
end)
Archipelago:AddLocationHandler("location", function(id, name)
  log("location", id, name)
end)
Archipelago:AddRetrievedHandler("retrieved", function(key, value, extra)
  log("retrieved", key, value, value & 4, extra)
end)
Archipelago:AddSetReplyHandler("set reply", function(key, value, old)
  log("set_reply", key, value, old)
end)
Archipelago:AddBouncedHandler("bounced", function(packet)
  log("bounced", packet.data.type, packet.data.mapId)
end)
