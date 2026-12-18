--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Reusable Modular Equipment Framework for NVForever Code Mods API 0.6.
--
-- Responsibilities:
--   * Data-driven registration of arbitrary named slots, attachment mods, and weapon calibrations
--   * Compatibility validation (weapon support, conflict groups, prerequisites, inventory count)
--   * Anti-duplication inventory consumption on install and return on uninstall
--   * Per-weapon-identity save persistence via `storage` (isolated per save & per weapon)
--   * On-change synchronization of `equipment.set` / `equipment.clear` (never per-frame)
--   * Clean lifecycle for `scene.define` / `scene.undefine`, `vfx.spawn_mesh_instance`, and `scene.bind("prop", ...)`
--   * Preserves native `m.mods` bitmask verbatim (never overwrites native weapon mod slots)

ModularEquipment = {}
ModularEquipment.__index = ModularEquipment

local DEFAULT_PLAYER = 0x14

-- ---------------------------------------------------------------------------
-- Pure-Luau JSON Codec (safe for sandboxed Luau without external libraries)
-- ---------------------------------------------------------------------------

local function json_escape(s: string): string
    local out = s:gsub("\\", "\\\\")
        :gsub('"', '\\"')
        :gsub("\b", "\\b")
        :gsub("\f", "\\f")
        :gsub("\n", "\\n")
        :gsub("\r", "\\r")
        :gsub("\t", "\\t")
    out = out:gsub("[%z\1-\31]", function(c: string): string
        return string.format("\\u%04x", string.byte(c))
    end)
    return '"' .. out .. '"'
end

local function is_array(t: { [any]: any }): (boolean, number)
    local count = 0
    local max_i = 0
    for k, _ in pairs(t) do
        if type(k) ~= "number" or k < 1 or math.floor(k) ~= k then
            return false, 0
        end
        count += 1
        if k > max_i then
            max_i = k
        end
    end
    return max_i == count, count
end

local function encode_val(v: any): string
    local tv = type(v)
    if tv == "nil" then
        return "null"
    elseif tv == "boolean" then
        return if v then "true" else "false"
    elseif tv == "number" then
        if v ~= v or v == math.huge or v == -math.huge then
            return "0"
        end
        return string.format("%.6g", v)
    elseif tv == "string" then
        return json_escape(v)
    elseif tv == "table" then
        local arr, n = is_array(v)
        local parts = {}
        if arr and n > 0 then
            for i = 1, n do
                table.insert(parts, encode_val(v[i]))
            end
            return "[" .. table.concat(parts, ",") .. "]"
        else
            local keys = {}
            for k, val in pairs(v) do
                if type(k) == "string" and val ~= nil then
                    table.insert(keys, k)
                end
            end
            table.sort(keys)
            for _, k in ipairs(keys) do
                table.insert(parts, json_escape(k) .. ":" .. encode_val(v[k]))
            end
            return "{" .. table.concat(parts, ",") .. "}"
        end
    end
    return "null"
end

function ModularEquipment.json_encode(v: any): string
    return encode_val(v)
end

local function decode_val(s: string, pos: number): (any, number)
    local n = #s
    local function skip_ws(i: number): number
        while i <= n do
            local b = string.byte(s, i)
            if b == 32 or b == 9 or b == 10 or b == 13 then
                i += 1
            else
                break
            end
        end
        return i
    end

    pos = skip_ws(pos)
    if pos > n then
        error("unexpected end of JSON")
    end
    local ch = string.sub(s, pos, pos)
    if ch == '"' then
        local i = pos + 1
        local buf = {}
        while i <= n do
            local c = string.sub(s, i, i)
            if c == '"' then
                return table.concat(buf), i + 1
            elseif c == "\\" then
                local nxt = string.sub(s, i + 1, i + 1)
                if nxt == '"' or nxt == "\\" or nxt == "/" then
                    table.insert(buf, nxt)
                    i += 2
                elseif nxt == "b" then
                    table.insert(buf, "\b"); i += 2
                elseif nxt == "f" then
                    table.insert(buf, "\f"); i += 2
                elseif nxt == "n" then
                    table.insert(buf, "\n"); i += 2
                elseif nxt == "r" then
                    table.insert(buf, "\r"); i += 2
                elseif nxt == "t" then
                    table.insert(buf, "\t"); i += 2
                elseif nxt == "u" then
                    local hex = string.sub(s, i + 2, i + 5)
                    local code = tonumber(hex, 16) or 32
                    if code < 128 then
                        table.insert(buf, string.char(code))
                    else
                        table.insert(buf, "?")
                    end
                    i += 6
                else
                    error("bad escape")
                end
            else
                table.insert(buf, c)
                i += 1
            end
        end
        error("unterminated string")
    elseif ch == "{" then
        local obj = {}
        pos = skip_ws(pos + 1)
        if string.sub(s, pos, pos) == "}" then
            return obj, pos + 1
        end
        while true do
            local k: any
            k, pos = decode_val(s, pos)
            if type(k) ~= "string" then
                error("object key must be string")
            end
            pos = skip_ws(pos)
            if string.sub(s, pos, pos) ~= ":" then
                error("expected ':'")
            end
            local val: any
            val, pos = decode_val(s, pos + 1)
            obj[k] = val
            pos = skip_ws(pos)
            local sep = string.sub(s, pos, pos)
            if sep == "}" then
                return obj, pos + 1
            elseif sep == "," then
                pos += 1
            else
                error("expected ',' or '}'")
            end
        end
    elseif ch == "[" then
        local arr = {}
        pos = skip_ws(pos + 1)
        if string.sub(s, pos, pos) == "]" then
            return arr, pos + 1
        end
        while true do
            local val: any
            val, pos = decode_val(s, pos)
            table.insert(arr, val)
            pos = skip_ws(pos)
            local sep = string.sub(s, pos, pos)
            if sep == "]" then
                return arr, pos + 1
            elseif sep == "," then
                pos += 1
            else
                error("expected ',' or ']'")
            end
        end
    elseif string.sub(s, pos, pos + 3) == "true" then
        return true, pos + 4
    elseif string.sub(s, pos, pos + 4) == "false" then
        return false, pos + 5
    elseif string.sub(s, pos, pos + 3) == "null" then
        return nil, pos + 4
    else
        local num_str = string.match(s, "^%-?%d+%.?%d*[eE]?[%+%-]?%d*", pos)
        if not num_str or #num_str == 0 then
            error("invalid JSON token at " .. tostring(pos))
        end
        local num = tonumber(num_str)
        if num == nil then
            error("invalid JSON number")
        end
        return num, pos + #num_str
    end
end

function ModularEquipment.json_decode(s: string?): any
    if not s or #s == 0 then
        return nil
    end
    local ok, val = pcall(function()
        local out, _ = decode_val(s, 1)
        return out
    end)
    if not ok then
        return nil
    end
    return val
end

-- ---------------------------------------------------------------------------
-- Vector / Socket Math Helpers
-- ---------------------------------------------------------------------------

local function v3_copy(v: { x: number, y: number, z: number }): { x: number, y: number, z: number }
    return { x = v.x, y = v.y, z = v.z }
end

local function v3_norm(v: { x: number, y: number, z: number }): { x: number, y: number, z: number }
    local len = math.sqrt(v.x * v.x + v.y * v.y + v.z * v.z)
    if len < 1e-6 then
        return { x = 1, y = 0, z = 0 }
    end
    return { x = v.x / len, y = v.y / len, z = v.z / len }
end

local function v3_cross(a: { x: number, y: number, z: number }, b: { x: number, y: number, z: number }): { x: number, y: number, z: number }
    return {
        x = a.y * b.z - a.z * b.y,
        y = a.z * b.x - a.x * b.z,
        z = a.x * b.y - a.y * b.x,
    }
end

-- Transform a local offset {x=forward, y=up, z=right} in socket space into weapon model space.
local function socket_local_to_model(socket: any, local_off: { x: number, y: number, z: number }): { x: number, y: number, z: number }
    local fwd = v3_norm(socket.forward or { x = 1, y = 0, z = 0 })
    local up_in = v3_norm(socket.up or { x = 0, y = 1, z = 0 })
    local right = v3_norm(v3_cross(fwd, up_in))
    local up = v3_norm(v3_cross(right, fwd))
    return {
        x = socket.pos.x + fwd.x * local_off.x + up.x * local_off.y + right.x * local_off.z,
        y = socket.pos.y + fwd.y * local_off.x + up.y * local_off.y + right.y * local_off.z,
        z = socket.pos.z + fwd.z * local_off.x + up.z * local_off.y + right.z * local_off.z,
    }
end

local function normalize_socket(s: any): any
    local fwd = v3_norm(s.forward or { x = 1, y = 0, z = 0 })
    local up_in = v3_norm(s.up or { x = 0, y = 1, z = 0 })
    local right = v3_norm(v3_cross(fwd, up_in))
    local up = v3_norm(v3_cross(right, fwd))
    return {
        pos = v3_copy(s.pos),
        forward = fwd,
        up = up,
        radius = s.radius or 1.0,
    }
end

-- ---------------------------------------------------------------------------
-- Constructor & Registry
-- ---------------------------------------------------------------------------

function ModularEquipment.new(opts: { [string]: any }?)
    local cfg = opts or {}
    local self = setmetatable({
        storage_prefix = cfg.storage_prefix or "mod_eq_v1:",
        player_ref = cfg.player_ref or DEFAULT_PLAYER,
        log_prefix = cfg.log_prefix or "modular-equipment",
        identity_fn = cfg.identity_fn,
        identity_check_interval = cfg.identity_check_interval or 0.5,
        identity_check_accum = 0.0,
        slots = {} :: { [string]: any },
        slot_order = {} :: { string },
        mods = {} :: { [string]: any },
        mod_order = {} :: { string },
        weapons = {} :: { [string]: any },
        weapon_order = {} :: { string },
        form_cache = {} :: { [string]: number },
        instance_cache = {} :: { form: number?, model_id: string?, instance: string? },
        loadouts = {} :: { [string]: { [string]: string } }, -- identity -> { slot_id = mod_id }
        custom_slots = {} :: { [string]: any },
        custom_mods = {} :: { [string]: any },
        active = {
            identity = nil :: string?,
            form = nil :: number?,
            model_id = nil :: string?,
            asset = nil :: string?,
            mods_mask = nil :: number?,
            drawn = nil :: boolean?,
            equipment_sig = nil :: string?,
            equipment_applied = false,
            prop_handles = {} :: { [string]: any },
            prop_scales = {} :: { [string]: number },
            prop_drawn = {} :: { [string]: boolean },
            bound_handles = {} :: { [string]: any },
            binding_age = {} :: { [string]: number },
            failed_binds = {} :: { [string]: number },
            visual_specs = {} :: { [string]: any },
            defined_sockets = {} :: { { asset: string, name: string } },
            pending_binds = {} :: { [string]: any },
        },
        dirty = true,
        last_error = nil :: string?,
    }, ModularEquipment)
    return self
end

function ModularEquipment:register_slot(spec: { [string]: any }): (boolean, string?)
    if type(spec) ~= "table" or type(spec.id) ~= "string" or #spec.id == 0 then
        return false, "slot spec requires non-empty string id"
    end
    local id = spec.id
    local is_new = self.slots[id] == nil
    self.slots[id] = {
        id = id,
        label = spec.label or id,
        order = spec.order or (#self.slot_order + 1) * 10,
        exclusive_group = spec.exclusive_group,
        description = spec.description or "",
        allow_any_weapon = spec.allow_any_weapon == true,
        default_socket = if spec.default_socket then normalize_socket(spec.default_socket) else nil,
        is_custom = spec.is_custom == true,
    }
    if is_new then
        table.insert(self.slot_order, id)
        table.sort(self.slot_order, function(a, b)
            local sa, sb = self.slots[a], self.slots[b]
            if sa.order ~= sb.order then
                return sa.order < sb.order
            end
            return a < b
        end)
    end
    return true, nil
end

function ModularEquipment:register_mod(spec: { [string]: any }): (boolean, string?)
    if type(spec) ~= "table" or type(spec.id) ~= "string" or #spec.id == 0 then
        return false, "mod spec requires non-empty string id"
    end
    if type(spec.slot) ~= "string" or #spec.slot == 0 then
        return false, "mod spec requires slot id"
    end
    local id = spec.id
    local is_new = self.mods[id] == nil
    local stats = spec.stats or {}
    self.mods[id] = {
        id = id,
        name = spec.name or id,
        slot = spec.slot,
        item = spec.item, -- number or { editor_id, plugin, local_id, fallback_id, label }
        asset = spec.asset, -- optional "assets/*.glb"
        scale = spec.scale or 1.0,
        offset = spec.offset or { x = 0, y = 0, z = 0 },
        compatible_weapons = spec.compatible_weapons, -- nil / "any" / { weapon_id = true } or array
        weapon_tags = spec.weapon_tags, -- optional { tag = true }
        conflicts = spec.conflicts or {}, -- array or map of mod_ids
        requires = spec.requires or {}, -- array of { slot = ..., mod = ... }
        exclusive_group = spec.exclusive_group,
        stats = {
            damage = stats.damage or 1.0,
            spread = stats.spread or 1.0,
            recoil = stats.recoil or 1.0,
            sight_fov = stats.sight_fov,
        },
        optic = spec.optic, -- nil or { local_pos = {x,y,z}, forward?, up?, radius? }
        grip = spec.grip,   -- nil or { local_pos = {x,y,z}, forward?, up?, radius? }
        description = spec.description or "",
        is_custom = spec.is_custom == true,
    }
    if is_new then
        table.insert(self.mod_order, id)
    end
    return true, nil
end

function ModularEquipment:register_weapon(spec: { [string]: any }): (boolean, string?)
    if type(spec) ~= "table" or type(spec.id) ~= "string" or #spec.id == 0 then
        return false, "weapon spec requires non-empty string id"
    end
    local sockets = {}
    if type(spec.slots) == "table" then
        for slot_id, s in pairs(spec.slots) do
            if type(s) == "table" and s.pos then
                sockets[slot_id] = {
                    socket = normalize_socket(s),
                    scale = s.scale or 1.0,
                    allowed_mods = s.allowed_mods,
                    native_mask = s.native_mask,
                }
            elseif s == true then
                sockets[slot_id] = { socket = nil, scale = 1.0 }
            end
        end
    end
    local id = spec.id
    local is_new = self.weapons[id] == nil
    self.weapons[id] = {
        id = id,
        name = spec.name or id,
        editor_id = spec.editor_id,
        form_id = spec.form_id,
        base_sight_fov = spec.base_sight_fov or 45.0,
        asset_match = if spec.asset_match then string.lower(spec.asset_match) else nil,
        tags = spec.tags or {},
        slots = sockets,
    }
    if is_new then
        table.insert(self.weapon_order, id)
    end
    return true, nil
end

-- ---------------------------------------------------------------------------
-- Item & Weapon Resolution
-- ---------------------------------------------------------------------------

function ModularEquipment:resolve_item_form(item_spec: any): (number?, string?)
    if type(item_spec) == "number" then
        return item_spec, nil
    end
    if type(item_spec) ~= "table" then
        return nil, "missing item specification"
    end
    local cache_key = tostring(item_spec.editor_id or "")
        .. "|" .. tostring(item_spec.plugin or "")
        .. "|" .. tostring(item_spec.local_id or item_spec.fallback_id or "")
    local cached = self.form_cache[cache_key]
    if cached then
        return cached, nil
    end
    local resolved: number? = nil
    if item_spec.editor_id and forms and forms.by_editor_id then
        local ok, id = pcall(forms.by_editor_id, item_spec.editor_id)
        if ok and type(id) == "number" and id > 0 then
            resolved = id
        end
    end
    if not resolved and item_spec.plugin and item_spec.local_id and forms and forms.resolve then
        local ok, id = pcall(forms.resolve, item_spec.plugin, item_spec.local_id)
        if ok and type(id) == "number" and id > 0 then
            resolved = id
        end
    end
    if not resolved and type(item_spec.fallback_id) == "number" and item_spec.fallback_id > 0 then
        resolved = item_spec.fallback_id
    end
    if resolved then
        self.form_cache[cache_key] = resolved
        return resolved, nil
    end
    return nil, "could not resolve item FormID"
end

function ModularEquipment:item_count(mod_def: any): number
    local fid = self:resolve_item_form(mod_def.item)
    if not fid or not inventory or not inventory.count then
        return 0
    end
    local ok, cnt = pcall(inventory.count, self.player_ref, fid)
    if ok and type(cnt) == "number" then
        return math.max(0, math.floor(cnt))
    end
    return 0
end

function ModularEquipment:resolve_weapon(model: any): any
    if not model or not model.form or model.form == 0 then
        return nil
    end
    local ed = if model.editor_id then string.lower(model.editor_id) else ""
    local asset = if model.asset then string.lower(model.asset) else ""
    for _, wid in ipairs(self.weapon_order) do
        local w = self.weapons[wid]
        if w.form_id and w.form_id == model.form then
            return w
        end
        if w.editor_id and #ed > 0 and string.lower(w.editor_id) == ed then
            return w
        end
        if w.asset_match and #asset > 0 and string.find(asset, w.asset_match, 1, true) then
            return w
        end
    end
    -- Generic fallback descriptor so arbitrary user-defined slots/mods still work on any gun.
    return {
        id = string.format("generic_%08x", model.form),
        name = if #model.editor_id > 0 then model.editor_id else string.format("Weapon 0x%08X", model.form),
        editor_id = model.editor_id,
        form_id = model.form,
        tags = { generic = true },
        slots = {},
        is_generic = true,
    }
end

function ModularEquipment:resolve_instance(model: any, force_refresh: boolean?): string?
    if not model or not model.form or model.form == 0 then
        return nil
    end
    local ic = self.instance_cache
    if not force_refresh and ic.form == model.form and ic.model_id == model.id and ic.instance then
        return ic.instance
    end
    if equipment and equipment.identity then
        local ok, id_or_nil, err = pcall(equipment.identity, model.form)
        if ok and type(id_or_nil) == "string" and #id_or_nil > 0 then
            ic.form = model.form
            ic.model_id = model.id
            ic.instance = id_or_nil
            return id_or_nil
        else
            self:invalidate_identity()
            if not ok or err then
                local msg = if type(err) == "table" then err.message else tostring(err or id_or_nil)
                -- Inventory can switch before the new model is published.
                if msg ~= "expected a single equipped weapon" then
                    log.warn(self.log_prefix .. ": equipment.identity failed: " .. msg)
                end
            end
            return nil
        end
    end
    return nil
end

function ModularEquipment:invalidate_identity()
    self.instance_cache = { form = nil, model_id = nil, instance = nil }
    self.identity_check_accum = 0.0
end

function ModularEquipment:identity_key(model: any, force_refresh: boolean?): string?
    if not model or not model.form or model.form == 0 then
        return nil
    end
    if self.identity_fn then
        return self.identity_fn(model)
    end
    if equipment and equipment.identity then
        local inst = self:resolve_instance(model, force_refresh)
        if not inst then
            -- Identity lost (or item no longer equipped): do not fall back to base form.
            return nil
        end
        return "inst:" .. inst
    end
    -- Fallback only when host equipment.identity API is absent.
    return string.format("form_%08x", model.form)
end

-- ---------------------------------------------------------------------------
-- Persistence (via `storage`, per-save & per-weapon-identity)
-- ---------------------------------------------------------------------------

function ModularEquipment:_storage_key(identity: string): string
    return self.storage_prefix .. "w:" .. identity
end

function ModularEquipment:_custom_key(): string
    return self.storage_prefix .. "custom_defs"
end

function ModularEquipment:get_loadout(identity: string?): { [string]: string }
    if not identity then
        return {}
    end
    local cached = self.loadouts[identity]
    if cached then
        return cached
    end
    local loaded: { [string]: string } = {}
    if storage and storage.get then
        local ok, raw = pcall(storage.get, self:_storage_key(identity))
        if ok and type(raw) == "string" and #raw > 0 then
            local decoded = ModularEquipment.json_decode(raw)
            if type(decoded) == "table" and type(decoded.slots) == "table" then
                for slot_id, mod_id in pairs(decoded.slots) do
                    if type(slot_id) == "string" and type(mod_id) == "string" then
                        loaded[slot_id] = mod_id
                    end
                end
            end
        end
    end
    self.loadouts[identity] = loaded
    return loaded
end

function ModularEquipment:_save_loadout(identity: string, loadout: { [string]: string }, model: any?): (boolean, string?)
    if not storage or not storage.set then
        return false, "storage API unavailable (requires save permission)"
    end
    local has_any = false
    for _, _ in pairs(loadout) do
        has_any = true
        break
    end
    if not has_any then
        local ok, err = pcall(storage.remove, self:_storage_key(identity))
        if not ok then
            return false, tostring(err)
        end
        return true, nil
    end
    local payload = {
        v = 1,
        identity = identity,
        form = if model then model.form else nil,
        editor_id = if model then model.editor_id else nil,
        slots = loadout,
    }
    local encoded = ModularEquipment.json_encode(payload)
    local ok, err = pcall(storage.set, self:_storage_key(identity), encoded)
    if not ok then
        return false, tostring(err)
    end
    return true, nil
end

function ModularEquipment:save_custom_definitions(): (boolean, string?)
    if not storage or not storage.set then
        return false, "storage API unavailable"
    end
    if not next(self.custom_slots) and not next(self.custom_mods) then
        if storage.remove then
            local ok, err = pcall(storage.remove, self:_custom_key())
            if not ok then
                return false, tostring(err)
            end
        end
        return true, nil
    end
    local payload = {
        slots = self.custom_slots,
        mods = self.custom_mods,
    }
    local ok, err = pcall(storage.set, self:_custom_key(), ModularEquipment.json_encode(payload))
    if not ok then
        return false, tostring(err)
    end
    return true, nil
end

function ModularEquipment:register_custom_slot(spec: { [string]: any }): (boolean, string?)
    spec.is_custom = true
    local ok, err = self:register_slot(spec)
    if not ok then
        return false, err
    end
    self.custom_slots[spec.id] = spec
    self:save_custom_definitions()
    self.dirty = true
    return true, nil
end

function ModularEquipment:register_custom_mod(spec: { [string]: any }): (boolean, string?)
    spec.is_custom = true
    local ok, err = self:register_mod(spec)
    if not ok then
        return false, err
    end
    self.custom_mods[spec.id] = spec
    self:save_custom_definitions()
    self.dirty = true
    return true, nil
end

local function prune_custom_entries(map: { [string]: any }, order: { string })
    local kept = {}
    for _, id in ipairs(order) do
        local entry = map[id]
        if entry and not entry.is_custom then
            table.insert(kept, id)
        else
            map[id] = nil
        end
    end
    for id, entry in pairs(map) do
        if entry and entry.is_custom then
            map[id] = nil
        end
    end
    table.clear(order)
    for _, id in ipairs(kept) do
        table.insert(order, id)
    end
end

function ModularEquipment:reload_from_storage()
    self:invalidate_identity()
    self.loadouts = {}
    -- Purge prior save/session custom definitions so they cannot leak across saves or New Game.
    prune_custom_entries(self.slots, self.slot_order)
    prune_custom_entries(self.mods, self.mod_order)
    self.custom_slots = {}
    self.custom_mods = {}

    -- Re-apply custom slots/mods stored in this save and repopulate custom_slots/custom_mods.
    if storage and storage.get then
        local ok, raw = pcall(storage.get, self:_custom_key())
        if ok and type(raw) == "string" and #raw > 0 then
            local decoded = ModularEquipment.json_decode(raw)
            if type(decoded) == "table" then
                if type(decoded.slots) == "table" then
                    for _, spec in pairs(decoded.slots) do
                        if type(spec) == "table" and type(spec.id) == "string" and #spec.id > 0 then
                            spec.is_custom = true
                            if self:register_slot(spec) then
                                self.custom_slots[spec.id] = spec
                            end
                        end
                    end
                end
                if type(decoded.mods) == "table" then
                    for _, spec in pairs(decoded.mods) do
                        if type(spec) == "table" and type(spec.id) == "string" and #spec.id > 0 then
                            spec.is_custom = true
                            if self:register_mod(spec) then
                                self.custom_mods[spec.id] = spec
                            end
                        end
                    end
                end
            end
        end
    end
    self.dirty = true
end

-- ---------------------------------------------------------------------------
-- Compatibility Rules Engine
-- ---------------------------------------------------------------------------

local function list_or_map_has(tbl: any, key: string): boolean
    if type(tbl) ~= "table" then
        return false
    end
    if tbl[key] == true then
        return true
    end
    for _, v in ipairs(tbl) do
        if v == key then
            return true
        end
    end
    return false
end

function ModularEquipment:slot_supported_by_weapon(weapon_def: any, slot_id: string): boolean
    local slot_def = self.slots[slot_id]
    if not slot_def then
        return false
    end
    if weapon_def.slots and weapon_def.slots[slot_id] ~= nil then
        return true
    end
    return slot_def.allow_any_weapon == true or slot_def.is_custom == true
end

function ModularEquipment:slots_for_weapon(model: any): { any }
    local weapon_def = self:resolve_weapon(model)
    local out = {}
    for _, slot_id in ipairs(self.slot_order) do
        local s = self.slots[slot_id]
        if not weapon_def or self:slot_supported_by_weapon(weapon_def, slot_id) then
            table.insert(out, s)
        end
    end
    return out
end

function ModularEquipment:check_compatibility(model: any, slot_id: string, mod_id: string, opts: { ignore_inventory: boolean? }?): (boolean, string)
    if not model or not model.form or model.form == 0 then
        return false, "No equipped weapon detected on player (0x14)"
    end
    local slot_def = self.slots[slot_id]
    if not slot_def then
        return false, "Unknown slot: " .. tostring(slot_id)
    end
    local mod_def = self.mods[mod_id]
    if not mod_def then
        return false, "Unknown mod: " .. tostring(mod_id)
    end
    if mod_def.slot ~= slot_id then
        return false, "Mod belongs to slot '" .. mod_def.slot .. "', not '" .. slot_id .. "'"
    end

    local weapon_def = self:resolve_weapon(model)
    if not self:slot_supported_by_weapon(weapon_def, slot_id) then
        return false, weapon_def.name .. " does not support slot '" .. slot_def.label .. "'"
    end

    -- Weapon compatibility check (whitelist / tags / weapon allowed_mods)
    local w_slot = weapon_def.slots and weapon_def.slots[slot_id]
    if w_slot and w_slot.native_mask and bit32.band(model.mods or 0, w_slot.native_mask) ~= 0 then
        return false, "Remove the native attachment from this slot first"
    end
    if type(w_slot) == "table" and w_slot.allowed_mods ~= nil then
        if not list_or_map_has(w_slot.allowed_mods, mod_id) then
            return false, mod_def.name .. " is not calibrated for " .. weapon_def.name
        end
    elseif mod_def.compatible_weapons ~= nil and mod_def.compatible_weapons ~= "any" then
        if not list_or_map_has(mod_def.compatible_weapons, weapon_def.id) then
            return false, mod_def.name .. " is incompatible with " .. weapon_def.name
        end
    end

    if mod_def.weapon_tags ~= nil then
        local tag_ok = false
        for tag, enabled in pairs(mod_def.weapon_tags) do
            if enabled and weapon_def.tags and weapon_def.tags[tag] then
                tag_ok = true
                break
            end
        end
        if not tag_ok then
            return false, mod_def.name .. " lacks matching weapon frame tag"
        end
    end

    local identity = self:identity_key(model)
    local loadout = self:get_loadout(identity)

    if loadout[slot_id] == mod_id then
        return true, "Currently installed"
    end

    -- Prevent swapping out a part that another installed attachment requires.
    local current_in_slot = loadout[slot_id]
    if current_in_slot ~= nil and current_in_slot ~= mod_id then
        for other_slot, other_mod_id in pairs(loadout) do
            if other_slot ~= slot_id then
                local other_mod = self.mods[other_mod_id]
                if other_mod then
                    for _, req in ipairs(other_mod.requires) do
                        if type(req) == "table" and req.slot == slot_id and req.mod ~= nil and req.mod ~= mod_id then
                            return false, "Cannot swap: " .. other_mod.name .. " (" .. other_slot .. ") requires " .. req.mod
                        end
                    end
                end
            end
        end
    end

    -- Cross-slot conflicts (bidirectional) & exclusive groups
    for other_slot, other_mod_id in pairs(loadout) do
        if other_slot ~= slot_id then
            local other_mod = self.mods[other_mod_id]
            if list_or_map_has(mod_def.conflicts, other_mod_id) then
                return false, "Conflicts with " .. (if other_mod then other_mod.name else other_mod_id)
            end
            if other_mod and list_or_map_has(other_mod.conflicts, mod_id) then
                return false, "Blocked by " .. other_mod.name .. " (" .. other_slot .. ")"
            end
            if mod_def.exclusive_group and other_mod and other_mod.exclusive_group == mod_def.exclusive_group then
                return false, "Exclusive group '" .. mod_def.exclusive_group .. "' occupied by " .. other_mod.name
            end
        end
    end

    -- Prerequisites (`requires`)
    for _, req in ipairs(mod_def.requires) do
        if type(req) == "table" and type(req.slot) == "string" then
            local installed_in_req = loadout[req.slot]
            if not installed_in_req then
                return false, "Requires an attachment in slot '" .. req.slot .. "'"
            end
            if req.mod and installed_in_req ~= req.mod then
                local req_mod = self.mods[req.mod]
                return false, "Requires " .. (if req_mod then req_mod.name else req.mod) .. " in '" .. req.slot .. "'"
            end
        end
    end

    -- Inventory item availability
    if not (opts and opts.ignore_inventory) then
        local fid, ferr = self:resolve_item_form(mod_def.item)
        if not fid then
            return false, ferr or "Unresolved item FormID"
        end
        local cnt = self:item_count(mod_def)
        if cnt < 1 then
            return false, "Requires 1x inventory item (have 0)"
        end
    end

    return true, "Compatible & ready"
end

-- ---------------------------------------------------------------------------
-- Install / Swap / Uninstall (Anti-Duplication, Count-Validated)
-- ---------------------------------------------------------------------------

function ModularEquipment:install(model: any, slot_id: string, mod_id: string): (boolean, string)
    local ok, reason = self:check_compatibility(model, slot_id, mod_id)
    if not ok then
        self.last_error = reason
        return false, reason
    end
    local identity = self:identity_key(model, true)
    if not identity then
        return false, "No equipped weapon identity"
    end
    local loadout = self:get_loadout(identity)
    local old_mod_id = loadout[slot_id]
    if old_mod_id == mod_id then
        return true, "Already installed"
    end

    local new_mod = self.mods[mod_id]
    local new_form, ferr = self:resolve_item_form(new_mod.item)
    if not new_form then
        return false, ferr or "Failed to resolve item FormID"
    end

    local old_mod = if old_mod_id then self.mods[old_mod_id] else nil
    local old_form: number? = nil
    if old_mod then
        local of, of_err = self:resolve_item_form(old_mod.item)
        if not of then
            return false, "Cannot return swapped part (" .. tostring(of_err) .. ")"
        end
        old_form = of
    end

    -- Re-check live token immediately before mutating inventory or storage.
    local fresh_identity = self:identity_key(model, true)
    if not fresh_identity or fresh_identity ~= identity then
        self.dirty = true
        return false, "Equipped weapon identity changed or lost before install"
    end

    -- 1. Validate & consume 1 unit of the new mod BEFORE mutating storage or returning old mod.
    local before_count = self:item_count(new_mod)
    if before_count < 1 then
        return false, "Missing required item in inventory"
    end
    local rm_ok, rm_err = pcall(inventory.remove, self.player_ref, new_form, 1, true)
    if not rm_ok then
        return false, "inventory.remove failed: " .. tostring(rm_err)
    end
    local after_count = self:item_count(new_mod)
    if after_count > before_count - 1 then
        -- Defensive check in case host failed silently without throwing.
        return false, "Inventory count did not decrease on install"
    end

    -- 2. Update loadout & persist to save storage immediately; rollback inventory on failure.
    loadout[slot_id] = mod_id
    local save_ok, save_err = self:_save_loadout(identity, loadout, model)
    if not save_ok then
        loadout[slot_id] = old_mod_id
        pcall(inventory.add, self.player_ref, new_form, 1, true)
        return false, "Persistence failed (rolled back): " .. tostring(save_err)
    end

    -- 3. Refund 1 unit of replaced mod ONLY AFTER new state is safely persisted; rollback both on return failure.
    if old_form and old_mod then
        local before_old_count = self:item_count(old_mod)
        local add_ok, add_err = pcall(inventory.add, self.player_ref, old_form, 1, true)
        local after_old_count = self:item_count(old_mod)
        if not add_ok or after_old_count < before_old_count + 1 then
            loadout[slot_id] = old_mod_id
            local rb_save_ok = self:_save_loadout(identity, loadout, model)
            local added_delta = after_old_count - before_old_count
            if added_delta > 0 then
                pcall(inventory.remove, self.player_ref, old_form, added_delta, true)
            end
            pcall(inventory.add, self.player_ref, new_form, 1, true)
            local detail = if not add_ok then tostring(add_err) else "returned item count did not increase"
            log.warn(self.log_prefix .. ": swap refund failed (" .. detail .. "), rolled back=" .. tostring(rb_save_ok))
            return false, "Failed to return swapped part (rolled back): " .. detail
        end
    end

    self.dirty = true
    self.last_error = nil
    local msg = if old_mod
        then ("Swapped " .. old_mod.name .. " -> " .. new_mod.name)
        else ("Installed " .. new_mod.name)
    return true, msg
end

function ModularEquipment:uninstall(model: any, slot_id: string, force: boolean?): (boolean, string)
    local identity = self:identity_key(model, true)
    if not identity then
        return false, "No equipped weapon identity"
    end
    local loadout = self:get_loadout(identity)
    local old_mod_id = loadout[slot_id]
    if not old_mod_id then
        return false, "Slot is already empty"
    end
    local old_mod = self.mods[old_mod_id]

    -- Block removal if another installed mod depends on this slot unless forced.
    if not force then
        for other_slot, other_mod_id in pairs(loadout) do
            if other_slot ~= slot_id then
                local other_mod = self.mods[other_mod_id]
                if other_mod then
                    for _, req in ipairs(other_mod.requires) do
                        if req.slot == slot_id and (not req.mod or req.mod == old_mod_id) then
                            return false, "Required by " .. other_mod.name .. " (" .. other_slot .. ")"
                        end
                    end
                end
            end
        end
    end

    local old_form: number? = nil
    local before_old_count = 0
    if old_mod then
        local of, of_err = self:resolve_item_form(old_mod.item)
        if not of then
            return false, "Cannot return removed part (" .. tostring(of_err) .. ")"
        end
        old_form = of
        before_old_count = self:item_count(old_mod)
    end

    -- Re-check live token immediately before mutating storage or inventory.
    local fresh_identity = self:identity_key(model, true)
    if not fresh_identity or fresh_identity ~= identity then
        self.dirty = true
        return false, "Equipped weapon identity changed or lost before uninstall"
    end

    -- Persist removal BEFORE returning inventory item so reload cannot duplicate.
    loadout[slot_id] = nil
    local save_ok, save_err = self:_save_loadout(identity, loadout, model)
    if not save_ok then
        loadout[slot_id] = old_mod_id
        return false, "Persistence failed (aborted uninstall): " .. tostring(save_err)
    end

    if old_form and old_mod then
        local add_ok, add_err = pcall(inventory.add, self.player_ref, old_form, 1, true)
        local after_old_count = self:item_count(old_mod)
        if not add_ok or after_old_count < before_old_count + 1 then
            loadout[slot_id] = old_mod_id
            local rb_save_ok = self:_save_loadout(identity, loadout, model)
            local detail = if not add_ok then tostring(add_err) else "returned item count did not increase"
            log.warn(self.log_prefix .. ": uninstall refund failed (" .. detail .. "), rolled back=" .. tostring(rb_save_ok))
            return false, "Failed to return removed part (rolled back): " .. detail
        end
    end

    self.dirty = true
    self.last_error = nil
    return true, "Removed " .. (if old_mod then old_mod.name else old_mod_id)
end

function ModularEquipment:strip_all(model: any): (boolean, string)
    local identity = self:identity_key(model, true)
    if not identity then
        return false, "No equipped weapon identity"
    end
    local loadout = self:get_loadout(identity)
    local removed = 0
    local first_err: string? = nil
    -- Remove dependents first, then base slots (reverse slot order with force fallback).
    for i = #self.slot_order, 1, -1 do
        local sid = self.slot_order[i]
        if loadout[sid] then
            local ok, msg = self:uninstall(model, sid, true)
            if ok then
                removed += 1
            elseif not first_err then
                first_err = msg
            end
        end
    end
    -- Clean any remaining arbitrary slots not in slot_order.
    local extra = {}
    for sid, _ in pairs(loadout) do
        table.insert(extra, sid)
    end
    for _, sid in ipairs(extra) do
        local ok, msg = self:uninstall(model, sid, true)
        if ok then
            removed += 1
        elseif not first_err then
            first_err = msg
        end
    end
    if removed == 0 then
        return false, first_err or "No modular attachments installed"
    end
    return true, string.format("Removed %d attachment(s)", removed)
end

-- ---------------------------------------------------------------------------
-- Stats, Equipment Payload & Visual Prop Rebuild
-- ---------------------------------------------------------------------------

function ModularEquipment:compute_loadout_state(model: any, pending_slot: string?, pending_mod_id: string?): { [string]: any }
    local identity = self:identity_key(model)
    local weapon_def = self:resolve_weapon(model)
    local base_loadout = self:get_loadout(identity)
    local effective: { [string]: string } = {}
    for k, v in pairs(base_loadout) do
        effective[k] = v
    end
    if pending_slot and pending_mod_id then
        effective[pending_slot] = pending_mod_id
    end

    -- Keep the paid part in storage while a native attachment occupies its slot.
    -- Removing the native part resumes the saved setup with no second charge.
    if weapon_def then
        for slot, spec in pairs(weapon_def.slots) do
            if spec.native_mask and bit32.band(model.mods or 0, spec.native_mask) ~= 0 then
                effective[slot] = nil
            end
        end
    end
    local dmg = 1.0
    local spread = 1.0
    local recoil = 1.0
    local sight_fov: number? = nil
    local optic_pose: any = nil
    local grip_pose: any = nil
    local visuals: { any } = {}
    local installed_count = 0

    local ordered_slots = {}
    local seen = {}
    for _, sid in ipairs(self.slot_order) do
        if effective[sid] then
            table.insert(ordered_slots, sid)
            seen[sid] = true
        end
    end
    for sid, _ in pairs(effective) do
        if not seen[sid] then
            table.insert(ordered_slots, sid)
        end
    end

    for _, sid in ipairs(ordered_slots) do
        local mid = effective[sid]
        local mod_def = self.mods[mid]
        if mod_def then
            installed_count += 1
            dmg *= (mod_def.stats.damage or 1.0)
            spread *= (mod_def.stats.spread or 1.0)
            recoil *= (mod_def.stats.recoil or 1.0)
            if mod_def.stats.sight_fov then
                sight_fov = mod_def.stats.sight_fov
            end

            -- Resolve weapon-specific mount socket or slot default socket.
            local w_slot = weapon_def and weapon_def.slots and weapon_def.slots[sid]
            local slot_def = self.slots[sid]
            local socket = if type(w_slot) == "table" and w_slot.socket
                then w_slot.socket
                elseif slot_def then slot_def.default_socket
                else nil
            local socket_scale = if type(w_slot) == "table" and w_slot.scale then w_slot.scale else 1.0

            if socket then
                if mod_def.optic then
                    local o = mod_def.optic
                    local pos = if o.local_pos
                        then socket_local_to_model(socket, {
                            x = o.local_pos.x * socket_scale,
                            y = o.local_pos.y * socket_scale,
                            z = o.local_pos.z * socket_scale,
                        })
                        else v3_copy(socket.pos)
                    optic_pose = {
                        open_sight = o.open_sight == true,
                        pos = pos,
                        forward = o.forward or socket.forward,
                        up = o.up or socket.up,
                        radius = (o.radius or socket.radius or 0.9) * socket_scale,
                    }
                end
                if mod_def.grip then
                    local g = mod_def.grip
                    local pos = if g.local_pos
                        then socket_local_to_model(socket, {
                            x = g.local_pos.x * socket_scale,
                            y = g.local_pos.y * socket_scale,
                            z = g.local_pos.z * socket_scale,
                        })
                        else v3_copy(socket.pos)
                    grip_pose = {
                        pos = pos,
                        forward = g.forward or socket.forward,
                        up = g.up or socket.up,
                        radius = (g.radius or socket.radius or 0.9) * socket_scale,
                    }
                end
                if mod_def.asset and #mod_def.asset > 0 then
                    table.insert(visuals, {
                        slot = sid,
                        mod_id = mid,
                        asset = mod_def.asset,
                        socket_name = "cm06_" .. sid,
                        socket = socket,
                        scale = (mod_def.scale or 1.0) * socket_scale,
                        offset = mod_def.offset or { x = 0, y = 0, z = 0 },
                    })
                end
            end
        end
    end

    return {
        identity = identity,
        weapon_def = weapon_def,
        installed_count = installed_count,
        effective = effective,
        damage = dmg,
        spread = spread,
        recoil = recoil,
        sight_fov = sight_fov,
        optic = optic_pose,
        grip = grip_pose,
        visuals = visuals,
    }
end

function ModularEquipment:teardown_visuals(clear_equipment: boolean?)
    local a = self.active
    for _, h in pairs(a.bound_handles) do
        if scene and scene.unbind then
            pcall(scene.unbind, "prop", h)
        end
    end
    for _, h in pairs(a.prop_handles) do
        if mod_scope and mod_scope.release_handle then
            pcall(mod_scope.release_handle, h)
        end
    end
    for _, s in ipairs(a.defined_sockets) do
        if scene and scene.undefine then
            pcall(scene.undefine, s.asset, s.name)
        end
    end
    a.bound_handles = {}
    a.binding_age = {}
    a.failed_binds = {}
    a.prop_handles = {}
    a.prop_scales = {}
    a.prop_drawn = {}
    a.visual_specs = {}
    a.defined_sockets = {}
    a.pending_binds = {}
    a.drawn = nil

    if clear_equipment and a.equipment_applied then
        if equipment and equipment.clear then
            local ok, err = equipment.clear()
            if not ok then
                log.warn(self.log_prefix .. ": equipment.clear failed: " .. tostring(err and err.message or err))
            end
        end
        a.equipment_applied = false
        a.equipment_sig = nil
    end
end

local function equipment_signature(model: any, inst: string?, state: any): string
    local parts = {
        string.format("w=%u", model.form),
        string.format("i=%s", tostring(inst or "")),
        string.format("m=%u", model.mods or 0),
        string.format("d=%.4f", state.damage),
        string.format("s=%.4f", state.spread),
        string.format("r=%.4f", state.recoil),
        string.format("f=%s", tostring(state.sight_fov or "")),
    }
    if state.optic then
        local p = state.optic.pos
        table.insert(parts, string.format("o=%.3f,%.3f,%.3f,%.3f", p.x, p.y, p.z, state.optic.radius))
    end
    if state.grip then
        local p = state.grip.pos
        table.insert(parts, string.format("g=%.3f,%.3f,%.3f,%.3f", p.x, p.y, p.z, state.grip.radius))
    end
    return table.concat(parts, "|")
end

function ModularEquipment:_apply_equipment(model: any, state: any)
    local a = self.active
    if state.installed_count == 0 then
        if a.equipment_applied then
            if equipment and equipment.clear then
                local ok, err = equipment.clear()
                if not ok then
                    log.warn(self.log_prefix .. ": equipment.clear failed: " .. tostring(err and err.message or err))
                end
            end
            a.equipment_applied = false
            a.equipment_sig = nil
        end
        return
    end

    local inst = self:resolve_instance(model, false)
    if equipment and equipment.identity and not inst then
        if a.equipment_applied and equipment.clear then
            pcall(equipment.clear)
            a.equipment_applied = false
            a.equipment_sig = nil
        end
        return
    end
    local effective_fov = state.sight_fov or (state.weapon_def and state.weapon_def.base_sight_fov) or 45.0
    local sig = equipment_signature(model, inst, {
        damage = state.damage,
        spread = state.spread,
        recoil = state.recoil,
        sight_fov = effective_fov,
        optic = state.optic,
        grip = state.grip,
    })
    if a.equipment_applied and a.equipment_sig == sig then
        return
    end

    if equipment and equipment.set then
        -- Preserve native m.mods verbatim so vanilla weapon mods are never overwritten.
        local spec: { [string]: any } = {
            weapon = model.form,
            instance = inst,
            mods = model.mods or 0,
            damage = state.damage,
            spread = state.spread,
            recoil = state.recoil,
            sight_fov = math.clamp(effective_fov, 1.0, 120.0),
        }
        if state.optic then
            spec.optic = state.optic
            spec.open_sight = state.optic.open_sight == true
        end
        if state.grip then
            spec.grip = state.grip
        end
        local ok, err = equipment.set(spec)
        if ok then
            a.equipment_applied = true
            a.equipment_sig = sig
        else
            local msg = if type(err) == "table" then err.message else tostring(err)
            self.last_error = "equipment.set: " .. msg
            log.warn(self.log_prefix .. ": equipment.set failed: " .. msg)
        end
    end
end

function ModularEquipment:_release_slot_prop(slot_id: string)
    local a = self.active
    local bh = a.bound_handles[slot_id]
    if bh and scene and scene.unbind then
        pcall(scene.unbind, "prop", bh)
    end
    local ph = a.prop_handles[slot_id]
    if ph and mod_scope and mod_scope.release_handle then
        pcall(mod_scope.release_handle, ph)
    end
    a.bound_handles[slot_id] = nil
    a.binding_age[slot_id] = nil
    a.prop_handles[slot_id] = nil
    a.prop_scales[slot_id] = nil
    a.prop_drawn[slot_id] = nil
end

function ModularEquipment:_pump_pending_binds(model: any)
    local a = self.active
    if not next(a.pending_binds) then
        return
    end
    local completed = {}
    for slot_id, entry in pairs(a.pending_binds) do
        local node, _ = scene.find(model.id, entry.socket_name)
        if node then
            local prop, perr = vfx.spawn_mesh_instance({
                asset = entry.asset,
                transform = {
                    translation = node.world.pos,
                    scale = entry.scale,
                },
                visible = model.drawn == true,
            })
            if prop then
                local bok, berr = scene.bind("prop", prop, model.id, node.id, entry.offset, 0)
                if bok then
                    a.prop_handles[slot_id] = prop
                    a.prop_scales[slot_id] = entry.scale
                    a.prop_drawn[slot_id] = (model.drawn == true)
                    a.bound_handles[slot_id] = prop
                    a.binding_age[slot_id] = 0
                    table.insert(completed, slot_id)
                else
                    -- Never leave an unbound prop orphaned on scene.bind failure; release & retry.
                    if mod_scope and mod_scope.release_handle then
                        pcall(mod_scope.release_handle, prop)
                    end
                    entry.retries += 1
                    if entry.retries > 90 then
                        log.warn(self.log_prefix .. ": scene.bind prop failed for " .. slot_id .. ": " .. tostring(berr and berr.message))
                        table.insert(completed, slot_id)
                    end
                end
            else
                entry.retries += 1
                if entry.retries > 90 then
                    log.warn(self.log_prefix .. ": spawn_mesh_instance failed for " .. entry.asset .. ": " .. tostring(perr and perr.message))
                    table.insert(completed, slot_id)
                end
            end
        else
            entry.retries += 1
            if entry.retries > 90 then
                log.warn(self.log_prefix .. ": timed out waiting for socket node " .. entry.socket_name)
                table.insert(completed, slot_id)
            end
        end
    end
    for _, slot_id in ipairs(completed) do
        a.pending_binds[slot_id] = nil
    end
end

function ModularEquipment:_verify_bound_props(model: any)
    local a = self.active
    if not scene or not scene.bound then
        return
    end
    local lost = {}
    for slot_id, h in pairs(a.bound_handles) do
        local ok, is_bound = pcall(scene.bound, "prop", h)
        -- The script can run more than once before the renderer publishes
        -- the first pose. Age by game frames, never by callback count.
        if ok and is_bound then
            a.binding_age[slot_id] = -1
            a.failed_binds[slot_id] = nil
        else
            local age = a.binding_age[slot_id] or 0
            if age < 0 or (age > 0 and model.frame - age >= 8) then
                table.insert(lost, slot_id)
            elseif age == 0 then
                a.binding_age[slot_id] = math.max(1, model.frame)
            end
        end
    end
    for _, slot_id in ipairs(lost) do
        self:_release_slot_prop(slot_id)
        local spec = a.visual_specs[slot_id]
        local failures = (a.failed_binds[slot_id] or 0) + 1
        a.failed_binds[slot_id] = failures
        if failures > 3 then
            log.warn(self.log_prefix .. ": attachment unavailable for " .. slot_id)
        elseif spec and not a.pending_binds[slot_id] then
            local found_node = if scene.find then scene.find(model.id, spec.socket_name) else nil
            if not found_node and model.asset and #model.asset > 0 and scene.define then
                pcall(scene.define, model.asset, {
                    name = spec.socket_name,
                    pos = spec.socket.pos,
                    forward = spec.socket.forward,
                    up = spec.socket.up,
                    radius = spec.socket.radius or 1.0,
                })
            end
            a.pending_binds[slot_id] = {
                asset = spec.asset,
                socket_name = spec.socket_name,
                scale = spec.scale,
                offset = spec.offset,
                retries = 0,
            }
        end
    end
end

function ModularEquipment:sync(model: any, dt: number?)
    local a = self.active
    local force_id_check = false
    if model and model.form and model.form ~= 0 and type(dt) == "number" and dt > 0 then
        self.identity_check_accum += dt
        if self.identity_check_accum >= self.identity_check_interval then
            self.identity_check_accum = 0.0
            force_id_check = true
        end
    elseif not model or not model.form or model.form == 0 then
        self.identity_check_accum = 0.0
    end

    local identity = self:identity_key(model, force_id_check)

    -- Weapon unequipped / unloaded / identity lost: cleanly tear down visuals & clear equipment once.
    if not model or not identity then
        if a.identity ~= nil or a.equipment_applied or next(a.prop_handles) or #a.defined_sockets > 0 then
            self:teardown_visuals(true)
            self:invalidate_identity()
            a.identity = nil
            a.form = nil
            a.model_id = nil
            a.asset = nil
            a.mods_mask = nil
            self.dirty = false
        end
        return
    end

    local model_changed = (a.identity ~= identity)
        or (a.form ~= model.form)
        or (a.model_id ~= model.id)
        or (a.asset ~= model.asset)
    local mods_changed = (a.mods_mask ~= model.mods)

    if self.dirty or model_changed or mods_changed then
        local state = self:compute_loadout_state(model)
        self:_apply_equipment(model, state)

        if self.dirty or model_changed or mods_changed then
            self:teardown_visuals(false)
            a.identity = identity
            a.form = model.form
            a.model_id = model.id
            a.asset = model.asset
            a.mods_mask = model.mods

            for _, vis in ipairs(state.visuals) do
                a.visual_specs[vis.slot] = vis
                if model.asset and #model.asset > 0 and scene and scene.define then
                    local ok, derr = scene.define(model.asset, {
                        name = vis.socket_name,
                        pos = vis.socket.pos,
                        forward = vis.socket.forward,
                        up = vis.socket.up,
                        radius = vis.socket.radius or 1.0,
                    })
                    if ok then
                        table.insert(a.defined_sockets, { asset = model.asset, name = vis.socket_name })
                        a.pending_binds[vis.slot] = {
                            asset = vis.asset,
                            socket_name = vis.socket_name,
                            scale = vis.scale,
                            offset = vis.offset,
                            retries = 0,
                        }
                    else
                        log.warn(self.log_prefix .. ": scene.define failed for " .. vis.socket_name .. ": " .. tostring(derr and derr.message))
                    end
                end
            end
        else
            a.mods_mask = model.mods
        end
        self.dirty = false
    end

    -- Re-queue any bound prop whose node was lost/unbound by the engine, then pump pending binds.
    self:_verify_bound_props(model)
    self:_pump_pending_binds(model)

    -- Track drawn visibility per prop so delayed spawns never inherit stale drawn state.
    local is_drawn = model.drawn == true
    for slot_id, h in pairs(a.prop_handles) do
        if a.prop_drawn[slot_id] ~= is_drawn then
            local ok = pcall(vfx.update_mesh_instance, h, { translation = { x = 0, y = 0, z = 0 }, scale = a.prop_scales[slot_id] or 1.0 }, is_drawn)
            if ok then
                a.prop_drawn[slot_id] = is_drawn
            end
        end
    end
end

function ModularEquipment:mark_dirty()
    self.dirty = true
end

function ModularEquipment:shutdown()
    -- Rely on automatic host owner-retirement cleanup for equipment, bindings,
    -- sockets, and mesh instances; only clear local Lua state during shutdown.
    self:invalidate_identity()
    local a = self.active
    a.identity = nil
    a.form = nil
    a.model_id = nil
    a.asset = nil
    a.mods_mask = nil
    a.drawn = nil
    a.equipment_sig = nil
    a.equipment_applied = false
    a.bound_handles = {}
    a.binding_age = {}
    a.failed_binds = {}
    a.prop_handles = {}
    a.prop_scales = {}
    a.prop_drawn = {}
    a.visual_specs = {}
    a.defined_sockets = {}
    a.pending_binds = {}
end
