-- @CANOPUS_LUA_RELEASE@
local PENDING = "/data/canopus/boot.pending"

local function run(command)
    local ok = os.execute(command)
    return ok == true or ok == 0
end
local function read_all(path, mode)
    local file = io.open(path, mode or "rb")
    if not file then return nil end
    local data = file:read("a")
    file:close()
    return data
end
local function write_all(path, data)
    local file = io.open(path, "wb")
    if not file then return false end
    local ok = file:write(data)
    local closed = file:close()
    return ok ~= nil and closed ~= nil
end

local function log(message)
    local f = io.open("/data/canopus/boot.log", "a")
    if f then
        f:write(tostring(message) .. "\n")
        f:close()
    end
end

-- The Supervisor removes this counter a minute after its start sequence, once
-- the band has also lived through a screen wake. A start that dies before that
-- is retried twice. Then the start script goes, so later boots do not run `lua`
-- at all; the installer's Run writes it again.
local attempts = tonumber(read_all(PENDING)) or 0
if attempts >= 3 then
    os.remove("/data/canopus/b")
    log("boot: attempts exceeded limit, start script removed: " .. tostring(attempts))
    return
end
assert(write_all(PENDING, tostring(attempts + 1)))
log("boot: start attempt " .. tostring(attempts + 1))

local CMD_START_BOOT = 25
local request = string.pack("<I4I2I2I2I2I4I4I4I4I4I4",
    0x43504332, 36, 1, 2, 0, 36, CMD_START_BOOT, 1, 0, 0, 0)

local function load_supervisor()
    local present = io.open("/dev/canopus", "rb")
    if present then
        present:close()
        log("boot: /dev/canopus already present")
        return
    end
    -- @CANOPUS_BOOT_LOAD@
end

local function schedule_once()
    local control = io.open("/dev/canopus", "wb")
    if not control then return false, "open-write" end
    local wrote = control:write(request)
    control:close()
    if not wrote then return false, "write" end
    control = io.open("/dev/canopus", "rb")
    if not control then return false, "open-read" end
    local response = control:read(36)
    control:close()
    if response and #response == 36 and string.unpack("<I4", response, 29) == 5 then
        return true
    end
    return false, "rejected"
end

-- A cold boot can race the supervisor device node, and a START_BOOT arriving
-- before the UI owner timer is ready used to fail the whole boot attempt. Keep
-- retrying inside this boot before spending another boot.pending attempt.
for attempt = 1, 6 do
    load_supervisor()
    local ok, why = schedule_once()
    if ok then
        log("boot: scheduled boot successfully")
        return
    end
    log("boot: schedule attempt " .. tostring(attempt) .. " failed: " .. tostring(why))
    run("sleep 5")
end
log("boot: could not schedule boot")
