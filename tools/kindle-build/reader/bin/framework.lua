-- SPDX-License-Identifier: AGPL-3.0-or-later
-- Voyage's stock LIPC module uses the soft-float ABI. Keep it in a separate
-- LuaJIT process, never in Plato's statically linked hard-float process.
package.cpath = "/usr/lib/lua/?.so;" .. package.cpath
local lipc = require("liblipclua")
local ffi = require("ffi")
ffi.cdef("unsigned int sleep(unsigned int seconds);")
if arg[1] == "check" then
    assert(type(lipc.init) == "function")
    return
end

local ready = assert(arg[1])
local service = assert(lipc.init("com.lab126.kaf"))
local started = assert(service:register_int_property("frameworkStarted", "r"))
started.value = 1
service:set_string_property("com.lab126.blanket", "unload", "splash")
service:set_string_property("com.lab126.blanket", "unload", "screensaver")
assert(io.open(ready, "w")):close()
-- Keep the handle and its property reachable for the lifetime of the reader.
while started and service do ffi.C.sleep(5) end
