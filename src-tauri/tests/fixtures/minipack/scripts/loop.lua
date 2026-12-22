-- Over the instruction cap at load: PopTracker runs scripts uncapped (lua::capped).
local n = 0
for i = 1, 1000000 do n = n + 1 end
LOOP_COUNT = n
-- Never ends: the cap must stop it as a `$func` rule or a frame handler.
function endless() while true do end end
