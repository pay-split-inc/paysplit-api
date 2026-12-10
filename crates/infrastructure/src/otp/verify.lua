-- Check a code. A right one is used up; a wrong one costs a try.
-- Redis runs a script as a single step, so a code can't be used twice at once.
-- KEYS[1]: the stored code   ARGV[1]: the hash of what the person typed
-- Returns 1 if it's right.
local hash = redis.call('HGET', KEYS[1], 'hash')
if not hash then return 0 end

if hash == ARGV[1] then
  redis.call('DEL', KEYS[1])
  return 1
end

if redis.call('HINCRBY', KEYS[1], 'tries_left', -1) <= 0 then
  redis.call('DEL', KEYS[1])
end
return 0
