-- Count one attempt, and start the clock on the first one.
-- Redis runs a script as a single step, so two requests can't slip through together.
-- KEYS[1]: what we're counting   ARGV[1]: window in milliseconds
local count = redis.call('INCR', KEYS[1])
if count == 1 then
  redis.call('PEXPIRE', KEYS[1], ARGV[1])
end
return { count, redis.call('PTTL', KEYS[1]) }
