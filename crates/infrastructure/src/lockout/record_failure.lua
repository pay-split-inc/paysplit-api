-- Count one failure, and lock when there have been too many.
-- Redis runs a script as a single step, so two failures can't slip through together.
-- KEYS: 1 failures, 2 lock, 3 strikes (how many times it has been locked lately)
-- ARGV: 1 failures allowed, then in milliseconds: 2 window, 3 first lock,
--       4 longest lock, 5 how long strikes are remembered
-- Returns how many milliseconds it's locked for, or 0.

-- Failures during a lock don't extend it, or a stranger could lock you out for ever.
local remaining = redis.call('PTTL', KEYS[2])
if remaining > 0 then return remaining end

local failures = redis.call('INCR', KEYS[1])
if failures == 1 then redis.call('PEXPIRE', KEYS[1], ARGV[2]) end
if failures < tonumber(ARGV[1]) then return 0 end

local strikes = redis.call('INCR', KEYS[3])
redis.call('PEXPIRE', KEYS[3], ARGV[5])

-- Each strike doubles the lock, up to the longest.
local lock, longest = tonumber(ARGV[3]), tonumber(ARGV[4])
for _ = 2, strikes do
  lock = lock * 2
  if lock >= longest then
    lock = longest
    break
  end
end

-- %.0f keeps a big number out of 1e+15 form, which Redis refuses.
redis.call('SET', KEYS[2], '1', 'PX', string.format('%.0f', lock))
redis.call('DEL', KEYS[1])
return lock
