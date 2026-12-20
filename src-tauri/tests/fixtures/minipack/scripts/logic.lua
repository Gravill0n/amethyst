-- root only: no variant shadows this file. Access rule funcs for the rule tests.
function has(code, n)
  return Tracker:ProviderCountForCode(code) >= (tonumber(n) or 1)
end

-- Returns its argument: numbers and numeric strings count, "true" is true, "nil" is nil.
function value(v)
  if v == "true" then return true elseif v == "nil" then return nil end
  return v
end

boom_calls = 0
function boom()
  boom_calls = boom_calls + 1
  error("boom")
end
