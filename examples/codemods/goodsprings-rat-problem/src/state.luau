-- Shared state, constants, and save persistence for Goodsprings: A Rat Problem

GSRat = {
    PLAYER = 0x14,
    QUEST_KEY = "gs_rat_problem",
    WORLD_KEY = "gs_cellar_world",
    CELL_KEY = "gs_saloon_cellar",
    PORTAL_ENTER = "gs_saloon_cellar_hatch",
    PORTAL_EXIT = "gs_saloon_cellar_exit",
    LEDGER_INTERACT = "gs_bootlegger_ledger",

    -- Goodsprings Prospector Saloon exterior bulkhead placement (flush against the back stone wall, snapped to terrain!)
    EXTERIOR_HATCH_POS = { x = -68435, y = 4875, z = 8340 },
    EXTERIOR_RETURN_POS = { x = -68500, y = 4930, z = 8355 },

    -- Cellar interior coordinates (Z up, +Y North in game space; glTF +Y maps to +Z)
    CELLAR_SPAWN_POS = { x = 310, y = -220, z = 12 },
    WALL_POS = { x = 0, y = 362, z = 0 },
    LEDGER_POS = { x = -280, y = 240, z = 0 },
    NIGHTSTALKER_POS = { x = 0, y = 690, z = 12 },
    RAT_SPOTS = {
        { x = -110, y = 160, z = 12 },
        { x = 25, y = 210, z = 12 },
        { x = 130, y = 140, z = 12 },
    },

    -- Runtime flags
    interior_populated = false,
    loot_spawned = false,
    tick_accum = 0.0,
    pacified_rats = {},
    looted_keys = {},

    -- Quest stages
    STAGE_NONE = 0,
    STAGE_ACCEPTED = 10,
    STAGE_IN_CELLAR = 20,
    STAGE_WALL_FOUND = 30,
    STAGE_PREDATOR = 40,
    STAGE_RATS_KILLED = 45,
    STAGE_REPORT = 50,
    STAGE_COMPLETE = 100,

    -- Persistent state
    stage = 0,
    rats_killed = 0,
    wall_breached = false,
    predator_dead = false,
    ledger_read = false,
    ending = "none", -- "honest" | "hazard_pay" | "angry_trudy"

    -- Runtime handles (not persisted)
    in_cellar = false,
    cell_handle = nil,
    wall_prop = nil,
    wall_destruct_handle = nil,
    ledger_prop = nil,
    ledger_tex = nil,
    ledger_interact_handle = nil,
    music_handle = nil,
    active_scene = nil,
    pet_rats = {},       -- [ref_id] = true
    predator_ref = nil,
    vats_parts = {},
    lights = {},
    cmd_ids = {},
}

function GSRat.vec(x, y, z)
    return { x = x, y = y, z = z }
end

function GSRat.save()
    local payload = string.format(
        "%d|%d|%d|%d|%d|%s",
        GSRat.stage,
        GSRat.rats_killed,
        GSRat.wall_breached and 1 or 0,
        GSRat.predator_dead and 1 or 0,
        GSRat.ledger_read and 1 or 0,
        GSRat.ending
    )
    pcall(storage.set, "gs_rat_state_v1", payload)
end

function GSRat.load()
    local ok, raw = pcall(storage.get, "gs_rat_state_v1")
    if not ok or type(raw) ~= "string" or raw == "" then
        return
    end
    local s, rk, wb, pd, lr, en = string.match(raw, "^(%d+)|(%d+)|(%d+)|(%d+)|(%d+)|([%w_]+)$")
    if s then
        GSRat.stage = tonumber(s) or 0
        GSRat.rats_killed = tonumber(rk) or 0
        GSRat.wall_breached = (wb == "1")
        GSRat.predator_dead = (pd == "1")
        GSRat.ledger_read = (lr == "1")
        GSRat.ending = en or "none"
    end
end

function GSRat.resolve_form(edid)
    local ok, fid = pcall(forms.by_editor_id, edid)
    if ok and fid and fid ~= 0 then
        return fid
    end
    return nil
end

function GSRat.notify(msg)
    pcall(ui.show_message, msg)
    log.info("[goodsprings-rat-problem] " .. msg)
end
