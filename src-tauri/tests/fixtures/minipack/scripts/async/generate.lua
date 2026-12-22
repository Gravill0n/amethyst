-- Runs in RunScriptAsync's child state: only `arg` and pack-bound `require`.
local levels = require("async.levels")
return {
  Open = levels.normal,
  Gated = arg.counts.sword > 0 and levels.normal or levels.none,
}
