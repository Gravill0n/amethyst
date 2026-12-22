-- Over the instruction cap: PopTracker runs async scripts uncapped (lua::capped).
local n = 0
for i = 1, 1000000 do n = n + 1 end
return n
