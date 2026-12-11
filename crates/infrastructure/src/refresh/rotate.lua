-- Replace a session's refresh token.
-- Redis runs a script as a single step, so a token can't be replaced twice at once.
-- KEYS[1]: the session
-- ARGV:    1 hash of the token we were shown   2 hash of the one to replace it with
--          3 what the new one is made from     4 how long a retry is allowed, in ms
--          5 how long the new one lasts, in ms
local saved = redis.call('HMGET', KEYS[1], 'current', 'previous', 'nonce', 'replaced_at')
if not saved[1] then return { 'unknown', '' } end

local time = redis.call('TIME')
local now = time[1] * 1000 + math.floor(time[2] / 1000)

if ARGV[1] == saved[1] then
  redis.call('HSET', KEYS[1],
    'current', ARGV[2], 'previous', ARGV[1], 'nonce', ARGV[3], 'replaced_at', now)
  redis.call('PEXPIRE', KEYS[1], ARGV[5])
  return { 'renewed', ARGV[3] }
end

-- Two tabs at once, or our last answer got lost: give the same answer again.
if ARGV[1] == saved[2] and now - saved[4] <= tonumber(ARGV[4]) then
  return { 'renewed', saved[3] }
end
return { 'reused', '' }
