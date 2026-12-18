--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Modular Equipment Workbench (Code Mods API 0.6)
--
-- Interactive weapon loadout workbench + console test helpers built on the
-- reusable `ModularEquipment` module (`modular_equipment.luau`) and
-- data-driven catalog (`workbench_catalog.luau`).
--
-- Hotkey: K (configurable via `workbench_hotkey` in config.toml)
-- Console: ModEquip_Toggle, ModEquip_Status, ModEquip_GiveSampleParts,
--          ModEquip_TestFixture, ModEquip_Install, ModEquip_Remove,
--          ModEquip_Strip, ModEquip_Rebuild, ModEquip_RegisterSlot,
--          ModEquip_RegisterMod

local PLAYER = 0x14

local eq = ModularEquipment.new({
    storage_prefix = "mod_eq_v1:",
    player_ref = PLAYER,
    log_prefix = "modular-equipment",
})
WorkbenchCatalog.populate(eq)

local show_messages = true
local auto_apply_on_equip = true
local workbench_hotkey = "KeyK"

local panel: any = nil
local panel_open = false
local active_tab = 0
local selected_slot = "optic"
local selected_mod = "acog_4x"
local last_preview_asset = ""
local status_text = "Choose a slot and a part to preview its effects."
local custom_slot_draft = "laser_side"
local last_ui_refresh_key = ""
local ui_poll_accum = 0.0

-- Console function IDs
local fn_toggle = 0
local fn_open = 0
local fn_close = 0
local fn_status = 0
local fn_give = 0
local fn_fixture = 0
local fn_install = 0
local fn_remove = 0
local fn_strip = 0
local fn_rebuild = 0
local fn_reg_slot = 0
local fn_reg_mod = 0

local function read_config()
    local hk = config.get_text("workbench_hotkey")
    if hk and #hk > 0 then
        workbench_hotkey = hk
    end
    local sm = config.get_bool("show_messages")
    if sm ~= nil then
        show_messages = sm
    end
    local aa = config.get_bool("auto_apply_on_equip")
    if aa ~= nil then
        auto_apply_on_equip = aa
    end
end

local function toast(msg: string)
    status_text = msg
    log.info("modular-equipment: " .. msg)
    if show_messages and ui and ui.show_message then
        pcall(ui.show_message, "[Modular Equip] " .. msg)
    end
end

local function current_model(): any
    if not scene or not scene.model then
        return nil
    end
    local m = scene.model(PLAYER)
    return m
end

local function mods_for_slot(slot_id: string): { any }
    local out = {}
    for _, mid in ipairs(eq.mod_order) do
        local m = eq.mods[mid]
        if m and m.slot == slot_id then
            table.insert(out, m)
        end
    end
    return out
end

local function ensure_valid_selection(model: any)
    local slots = eq:slots_for_weapon(model)
    if #slots == 0 then
        return
    end
    local slot_ok = false
    for _, s in ipairs(slots) do
        if s.id == selected_slot then
            slot_ok = true
            break
        end
    end
    if not slot_ok then
        selected_slot = slots[1].id
    end

    local smods = mods_for_slot(selected_slot)
    local mod_ok = false
    for _, m in ipairs(smods) do
        if m.id == selected_mod then
            mod_ok = true
            break
        end
    end
    if not mod_ok then
        selected_mod = if #smods > 0 then smods[1].id else ""
    end
end

-- ---------------------------------------------------------------------------
-- Workbench UI (`ui_menus`)
-- ---------------------------------------------------------------------------

local function refresh_ui(force: boolean?)
    if not panel or not panel_open then
        return
    end
    local model = current_model()
    ensure_valid_selection(model)

    local identity = eq:identity_key(model)
    local weapon_def = eq:resolve_weapon(model)
    local loadout = eq:get_loadout(identity)
    local state = if model then eq:compute_loadout_state(model) else nil

    local sig_parts = {
        tostring(active_tab),
        tostring(identity or "none"),
        tostring(if model then model.mods else 0),
        selected_slot,
        selected_mod,
        status_text,
    }
    for _, sid in ipairs(eq.slot_order) do
        table.insert(sig_parts, sid .. "=" .. tostring(loadout[sid] or ""))
    end
    for _, mid in ipairs(eq.mod_order) do
        local md = eq.mods[mid]
        if md and md.slot == selected_slot then
            table.insert(sig_parts, mid .. ":" .. tostring(eq:item_count(md)))
        end
    end
    local refresh_key = table.concat(sig_parts, "|")
    if not force and refresh_key == last_ui_refresh_key then
        return
    end
    last_ui_refresh_key = refresh_key

    -- Weapon header
    local hdr_text: string
    if model and weapon_def then
        local n_inst = if state then state.installed_count else 0
        hdr_text = string.format(
            "%s    /    Copy %s    /    %d active parts",
            weapon_def.name,
            string.upper(string.sub(tostring(identity), -6)),
            n_inst
        )
    else
        hdr_text = "EQUIPPED: None (Draw or equip a weapon such as Service Rifle or 9mm Pistol)"
    end
    ui_menus.set_widget_value(panel, "weapon_header", { kind = "text", value = hdr_text })

    -- Slot list
    local slot_items = {}
    for _, s in ipairs(eq:slots_for_weapon(model)) do
        local inst_id = loadout[s.id]
        local inst_mod = if inst_id then eq.mods[inst_id] else nil
        table.insert(slot_items, {
            id = s.id,
            label = s.label,
            sublabel = if inst_mod and state and not state.effective[s.id] then "Stored while native mount is occupied"
                elseif inst_mod then inst_mod.name else "Empty slot",
            badge = if inst_mod then "ACTIVE" else "EMPTY",
        })
    end
    ui_menus.upsert_widget(panel, {
        widget_id = "slot_list",
        kind = "scroll-list",
        parent_tab = 0,
        order = 20,
        grid_span = 1,
        max_height_px = 185,
        selected_id = selected_slot,
        items = slot_items,
    })

    -- Mods list for selected slot
    local mod_items = {}
    for _, md in ipairs(mods_for_slot(selected_slot)) do
        local cnt = eq:item_count(md)
        local compat_ok, reason = eq:check_compatibility(model, selected_slot, md.id)
        local installed_here = (loadout[selected_slot] == md.id)
        local badge = if installed_here
            then "EQUIPPED"
            elseif compat_ok then string.format("READY x%d", cnt)
            elseif cnt < 1 then "x0"
            else "BLOCKED"
        table.insert(mod_items, {
            id = md.id,
            label = md.name,
            sublabel = string.format(
                "x%d | DMG %.2fx SPR %.2fx REC %.2fx | %s",
                cnt,
                md.stats.damage or 1.0,
                md.stats.spread or 1.0,
                md.stats.recoil or 1.0,
                reason
            ),
            badge = badge,
        })
    end
    ui_menus.upsert_widget(panel, {
        widget_id = "mod_list",
        kind = "scroll-list",
        parent_tab = 0,
        order = 21,
        grid_span = 1,
        max_height_px = 185,
        selected_id = selected_mod,
        items = mod_items,
    })

    -- 3D Preview update when asset changes
    local sel_mod = eq.mods[selected_mod]
    local preview_asset = if sel_mod and sel_mod.asset and #sel_mod.asset > 0
        then sel_mod.asset
        else "assets/acog_scope.glb"
    if preview_asset ~= last_preview_asset then
        last_preview_asset = preview_asset
        ui_menus.upsert_widget(panel, {
            widget_id = "part_preview",
            kind = "preview-3d",
            parent_tab = 0,
            order = 30,
            grid_span = 1,
            asset_path = preview_asset,
            width_px = 340,
            height_px = 200,
            yaw_deg = 32.0,
            pitch_deg = 16.0,
            zoom = 1.15,
            auto_spin_deg_per_sec = 24.0,
            bg_color = { r = 0.03, g = 0.04, b = 0.07, a = 1.0 },
        })
    end

    -- Stats & compatibility preview
    local preview_lines = {}
    if model and state then
        local cur_fov = if state.sight_fov then string.format("%.0f deg", state.sight_fov) else "Vanilla"
        local cur_optic = if state.optic then string.format("(%.2f, %.2f, %.2f r=%.2f)", state.optic.pos.x, state.optic.pos.y, state.optic.pos.z, state.optic.radius) else "None"
        local cur_grip = if state.grip then string.format("(%.2f, %.2f, %.2f)", state.grip.pos.x, state.grip.pos.y, state.grip.pos.z) else "None"
        table.insert(preview_lines, string.format(
            "CURRENT: DMG %.2fx | SPREAD %.2fx | RECOIL %.2fx | FOV %s",
            state.damage, state.spread, state.recoil, cur_fov
        ))
        table.insert(preview_lines, "MOUNTS: Optic " .. cur_optic .. " | Grip " .. cur_grip)
    else
        table.insert(preview_lines, "CURRENT: Equip a weapon to inspect live multipliers.")
    end

    local can_install = false
    if sel_mod then
        local ok, reason = eq:check_compatibility(model, selected_slot, sel_mod.id)
        local already = (loadout[selected_slot] == sel_mod.id)
        can_install = ok and (not already)
        if model then
            local proj = eq:compute_loadout_state(model, selected_slot, sel_mod.id)
            local pfov = if proj.sight_fov then string.format("%.0f deg", proj.sight_fov) else "Vanilla"
            table.insert(preview_lines, string.format(
                "PREVIEW (%s): DMG %.2fx | SPREAD %.2fx | RECOIL %.2fx | FOV %s",
                sel_mod.name, proj.damage, proj.spread, proj.recoil, pfov
            ))
        end
        table.insert(preview_lines, "RULE CHECK: " .. reason)
        if #sel_mod.description > 0 then
            table.insert(preview_lines, sel_mod.description)
        end
    end
    ui_menus.set_widget_value(panel, "stats_preview", { kind = "text", value = table.concat(preview_lines, "\n") })
    ui_menus.set_widget_value(panel, "status_banner", { kind = "text", value = "STATUS: " .. status_text })

    ui_menus.upsert_widget(panel, {
        widget_id = "install_btn",
        kind = "button",
        parent_tab = 0,
        order = 40,
        grid_span = 1,
        label = if loadout[selected_slot] ~= nil then "SWAP PART IN SLOT" else "INSTALL SELECTED PART",
        enabled = can_install,
        accent = true,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "remove_btn",
        kind = "button",
        parent_tab = 0,
        order = 41,
        grid_span = 1,
        label = "REMOVE SLOT PART",
        enabled = (model ~= nil and loadout[selected_slot] ~= nil),
        accent = false,
    })

    -- Tab 1: Compatibility matrix & equipment.set payload inspector
    local compat_rows = {}
    for _, mid in ipairs(eq.mod_order) do
        local md = eq.mods[mid]
        local ok, reason = eq:check_compatibility(model, md.slot, mid, { ignore_inventory = true })
        local cnt = eq:item_count(md)
        table.insert(compat_rows, {
            id = mid,
            label = string.format("[%s] %s", md.slot, md.name),
            sublabel = string.format("Inv: x%d | %s", cnt, reason),
            badge = if ok then "PASS" else "FAIL",
        })
    end
    ui_menus.upsert_widget(panel, {
        widget_id = "compat_list",
        kind = "scroll-list",
        parent_tab = 1,
        order = 12,
        grid_span = 2,
        max_height_px = 310,
        selected_id = selected_mod,
        items = compat_rows,
    })
    local payload_text = if model and state and state.installed_count > 0
        then string.format(
            "equipment.set({ weapon=0x%08X, instance=%s, mods=0x%X (preserved), damage=%.3f, spread=%.3f, recoil=%.3f, sight_fov=%.1f, optic=%s, grip=%s })",
            model.form,
            tostring(eq:resolve_instance(model) or "pending"),
            model.mods or 0,
            state.damage,
            state.spread,
            state.recoil,
            state.sight_fov or (state.weapon_def and state.weapon_def.base_sight_fov) or 45.0,
            if state.optic then "Set" else "nil",
            if state.grip then "Set" else "nil"
        )
        else "equipment.clear() active (no modular attachments on current weapon; vanilla stats/mods untouched)."
    ui_menus.set_widget_value(panel, "payload_preview", { kind = "text", value = payload_text })

    -- Tab 2: Custom slots/mods & opt-in sample parts summary
    local custom_summary = {}
    table.insert(custom_summary, string.format("Registered Slots (%d): %s", #eq.slot_order, table.concat(eq.slot_order, ", ")))
    table.insert(custom_summary, "Registered Mods (" .. tostring(#eq.mod_order) .. ") | Console: ModEquip_RegisterSlot, ModEquip_RegisterMod")
    local sample_counts = {}
    for _, sp in ipairs(WorkbenchCatalog.SAMPLE_PARTS) do
        local md = eq.mods[sp.mod_id]
        if md then
            table.insert(sample_counts, string.format("%s=x%d", sp.mod_id, eq:item_count(md)))
        end
    end
    table.insert(custom_summary, "Sample Inventory Counts: " .. table.concat(sample_counts, " | "))
    ui_menus.set_widget_value(panel, "custom_info", { kind = "text", value = table.concat(custom_summary, "\n") })
end

local function build_panel()
    if panel then
        ui_menus.destroy_panel(panel)
        panel = nil
    end
    local p, err = ui_menus.create_panel({
        panel_key = "modular_equipment_workbench",
        title = "MODULAR EQUIPMENT   /   WEAPON WORKBENCH",
        x = 0.08,
        y = 0.06,
        w = 0.84,
        h = 0.86,
        modal = true,
        layout = "grid",
        grid_columns = 2,
        bg_color = { r = 0.05, g = 0.06, b = 0.08, a = 0.94 },
        border_color = { r = 0.95, g = 0.66, b = 0.18, a = 0.96 },
        accent_color = { r = 0.28, g = 0.85, b = 0.96, a = 1.0 },
        visible = panel_open,
    })
    if not p then
        log.warn("modular-equipment: create_panel failed: " .. tostring(err and err.message))
        return
    end
    panel = p
    last_preview_asset = ""
    last_ui_refresh_key = ""

    ui_menus.upsert_widget(panel, {
        widget_id = "main_tabs",
        kind = "tabs",
        order = 0,
        grid_span = 2,
        labels = { "Workbench", "Compatibility & Rules", "Custom Slots & Parts" },
        active_index = active_tab,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "weapon_header",
        kind = "label",
        parent_tab = 0,
        order = 10,
        grid_span = 2,
        text = "EQUIPPED: ...",
        font_size = 13.5,
        color = { r = 0.96, g = 0.78, b = 0.34, a = 1.0 },
        align = "left",
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "part_preview",
        kind = "preview-3d",
        parent_tab = 0,
        order = 30,
        grid_span = 1,
        asset_path = "assets/acog_scope.glb",
        width_px = 340,
        height_px = 200,
        yaw_deg = 32.0,
        pitch_deg = 16.0,
        zoom = 1.15,
        auto_spin_deg_per_sec = 24.0,
        bg_color = { r = 0.03, g = 0.04, b = 0.07, a = 1.0 },
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "stats_preview",
        kind = "label",
        parent_tab = 0,
        order = 31,
        grid_span = 1,
        text = "Loading stats...",
        font_size = 12.0,
        color = { r = 0.86, g = 0.92, b = 0.96, a = 1.0 },
        align = "left",
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "install_btn",
        kind = "button",
        parent_tab = 0,
        order = 40,
        grid_span = 1,
        label = "INSTALL SELECTED PART",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "remove_btn",
        kind = "button",
        parent_tab = 0,
        order = 41,
        grid_span = 1,
        label = "REMOVE SLOT PART",
        enabled = true,
        accent = false,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "strip_btn",
        kind = "button",
        parent_tab = 0,
        order = 42,
        grid_span = 1,
        label = "STRIP ALL MODS",
        enabled = true,
        accent = false,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "rebuild_btn",
        kind = "button",
        parent_tab = 0,
        order = 43,
        grid_span = 1,
        label = "REBUILD VISUALS & CLOSE",
        enabled = true,
        accent = false,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "status_banner",
        kind = "label",
        parent_tab = 0,
        order = 50,
        grid_span = 2,
        text = "STATUS: Ready",
        font_size = 12.0,
        color = { r = 0.42, g = 0.92, b = 0.68, a = 1.0 },
        align = "left",
    })

    -- Tab 1 widgets
    ui_menus.upsert_widget(panel, {
        widget_id = "compat_hdr",
        kind = "label",
        parent_tab = 1,
        order = 10,
        grid_span = 2,
        text = "DATA-DRIVEN COMPATIBILITY MATRIX (WEAPON WHITELIST, CONFLICTS, PREREQUISITES)",
        font_size = 13.0,
        color = { r = 0.28, g = 0.85, b = 0.96, a = 1.0 },
        align = "left",
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "payload_preview",
        kind = "label",
        parent_tab = 1,
        order = 20,
        grid_span = 2,
        text = "equipment.clear()",
        font_size = 12.0,
        color = { r = 0.96, g = 0.78, b = 0.34, a = 1.0 },
        align = "left",
    })

    -- Tab 2 widgets
    ui_menus.upsert_widget(panel, {
        widget_id = "custom_hdr",
        kind = "label",
        parent_tab = 2,
        order = 10,
        grid_span = 2,
        text = "ARBITRARY SLOTS & OPT-IN SAMPLE PARTS (ZERO AUTO-GRANTS ON LOAD)",
        font_size = 13.0,
        color = { r = 0.28, g = 0.85, b = 0.96, a = 1.0 },
        align = "left",
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "custom_slot_input",
        kind = "text-input",
        parent_tab = 2,
        order = 11,
        grid_span = 1,
        label = "New Custom Slot ID",
        placeholder = "e.g. laser_side",
        text = custom_slot_draft,
        max_len = 32,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "add_custom_slot_btn",
        kind = "button",
        parent_tab = 2,
        order = 12,
        grid_span = 1,
        label = "REGISTER CUSTOM SLOT + DEMO PART",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "give_samples_btn",
        kind = "button",
        parent_tab = 2,
        order = 13,
        grid_span = 1,
        label = "GRANT SAMPLE PARTS (+1 EACH, OPT-IN)",
        enabled = true,
        accent = false,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "close_btn_tab2",
        kind = "button",
        parent_tab = 2,
        order = 14,
        grid_span = 1,
        label = "CLOSE WORKBENCH",
        enabled = true,
        accent = false,
    })

    ui_menus.upsert_widget(panel, {
        widget_id = "custom_info",
        kind = "label",
        parent_tab = 2,
        order = 20,
        grid_span = 2,
        text = "...",
        font_size = 12.0,
        color = { r = 0.85, g = 0.90, b = 0.94, a = 1.0 },
        align = "left",
    })

    if panel_open then
        refresh_ui(true)
    end
end

local function set_panel_open(open: boolean)
    if panel_open == open then
        return
    end
    panel_open = open
    if open and not panel then
        build_panel()
    end
    if panel then
        ui_menus.set_panel_visible(panel, open)
        if open then
            refresh_ui(true)
        end
    end
end

-- ---------------------------------------------------------------------------
-- Console Helpers & Actions
-- ---------------------------------------------------------------------------

local function give_sample_parts(count: number): string
    local qty = math.max(1, math.min(20, math.floor(count)))
    local granted = 0
    for _, sp in ipairs(WorkbenchCatalog.SAMPLE_PARTS) do
        local fid = eq:resolve_item_form(sp.item)
        if fid then
            local ok = pcall(inventory.add, PLAYER, fid, qty, false)
            if ok then
                granted += 1
            end
        end
    end
    local msg = string.format("Granted %dx each of %d sample attachment items", qty, granted)
    toast(msg)
    refresh_ui(true)
    return msg
end

local function run_test_fixture(preset: string?): string
    local key = if preset and #preset > 0 then string.lower(preset) else "service_rifle"
    local weap_spec = if key == "9mm" or key == "pistol" or key == "pistol_9mm"
        then WorkbenchCatalog.SAMPLE_WEAPONS.pistol_9mm
        else WorkbenchCatalog.SAMPLE_WEAPONS.service_rifle
    local weap_form = eq:resolve_item_form(weap_spec)
    if not weap_form then
        return "Failed to resolve weapon FormID for preset: " .. key
    end
    if inventory.count(PLAYER, weap_form) < 1 then
        pcall(inventory.add, PLAYER, weap_form, 1, false)
    end
    give_sample_parts(2)
    pcall(actors.equip, PLAYER, weap_form, false)
    eq:mark_dirty()
    local msg = "Fixture ready: equipped " .. weap_spec.name .. " + 2x sample parts"
    toast(msg)
    return msg
end

local function do_install(slot_id: string, mod_id: string): (boolean, string)
    local model = current_model()
    local ok, msg = eq:install(model, slot_id, mod_id)
    if ok then
        eq:sync(model)
        toast(msg)
    else
        status_text = msg
        log.warn("modular-equipment: install rejected: " .. msg)
    end
    refresh_ui(true)
    return ok, msg
end

local function do_remove(slot_id: string): (boolean, string)
    local model = current_model()
    local ok, msg = eq:uninstall(model, slot_id, false)
    if ok then
        eq:sync(model)
        toast(msg)
    else
        status_text = msg
        log.warn("modular-equipment: remove rejected: " .. msg)
    end
    refresh_ui(true)
    return ok, msg
end

local function do_strip(): (boolean, string)
    local model = current_model()
    local ok, msg = eq:strip_all(model)
    if ok then
        eq:sync(model)
        toast(msg)
    else
        status_text = msg
    end
    refresh_ui(true)
    return ok, msg
end

local function register_custom_slot_and_demo(slot_id: string, label: string?): (boolean, string)
    local clean_id = string.lower((slot_id:gsub("[^%w_%-]", "")))
    if #clean_id == 0 then
        return false, "Invalid slot id"
    end
    local ok, err = eq:register_custom_slot({
        id = clean_id,
        label = label or ("Custom: " .. clean_id),
        order = 100 + #eq.slot_order,
        allow_any_weapon = true,
        default_socket = {
            pos = { x = 16.0, y = 6.2, z = -1.6 },
            forward = { x = 1, y = 0, z = 0 },
            up = { x = 0, y = 1, z = 0 },
            radius = 0.65,
        },
        description = "User-defined custom attachment slot.",
    })
    if not ok then
        return false, tostring(err)
    end
    local demo_mod_id = "custom_pod_" .. clean_id
    eq:register_custom_mod({
        id = demo_mod_id,
        name = "Custom Sensor (" .. clean_id .. ")",
        slot = clean_id,
        item = { editor_id = "SensorModule", plugin = "FalloutNV.esm", local_id = 0x00022109 },
        asset = "assets/underbarrel_laser.glb",
        scale = 0.78,
        compatible_weapons = "any",
        stats = { damage = 1.03, spread = 0.92, recoil = 0.96 },
        description = "User-defined modular attachment bound to custom slot '" .. clean_id .. "'.",
    })
    selected_slot = clean_id
    selected_mod = demo_mod_id
    refresh_ui(true)
    return true, "Registered custom slot '" .. clean_id .. "' + mod '" .. demo_mod_id .. "'"
end

-- ---------------------------------------------------------------------------
-- Engine Callbacks
-- ---------------------------------------------------------------------------

function on_init()
    read_config()
    eq:reload_from_storage()

    input.register_action("modular_equip_toggle", workbench_hotkey)
    events.subscribe("tick")
    events.subscribe("equip")
    events.subscribe("unequip")
    events.subscribe("item-removed")
    events.subscribe("game-loaded")
    events.subscribe("new-game")
    events.subscribe("before-save")
    events_v02.subscribe("input-action")
    events_v03.subscribe("ui-menu")

    fn_toggle = script.register_function("ModEquip_Toggle", {}, "text")
    fn_open = script.register_function("ModEquip_Open", {}, "text")
    fn_close = script.register_function("ModEquip_Close", {}, "text")
    fn_status = script.register_function("ModEquip_Status", {}, "text")
    fn_give = script.register_function("ModEquip_GiveSampleParts", { { name = "count", kind = "int", optional = true } }, "text")
    fn_fixture = script.register_function("ModEquip_TestFixture", { { name = "preset", kind = "text", optional = true } }, "text")
    fn_install = script.register_function("ModEquip_Install", { { name = "slot", kind = "text" }, { name = "mod_id", kind = "text" } }, "text")
    fn_remove = script.register_function("ModEquip_Remove", { { name = "slot", kind = "text" } }, "text")
    fn_strip = script.register_function("ModEquip_Strip", {}, "text")
    fn_rebuild = script.register_function("ModEquip_Rebuild", {}, "text")
    fn_reg_slot = script.register_function("ModEquip_RegisterSlot", { { name = "slot_id", kind = "text" }, { name = "label", kind = "text", optional = true } }, "text")
    fn_reg_mod = script.register_function("ModEquip_RegisterMod", {
        { name = "mod_id", kind = "text" },
        { name = "slot_id", kind = "text" },
        { name = "name", kind = "text" },
        { name = "form_hex", kind = "text" },
        { name = "damage", kind = "number", optional = true },
        { name = "spread", kind = "number", optional = true },
        { name = "recoil", kind = "number", optional = true },
    }, "text")

    log.info("modular-equipment 0.6.0 ready | press " .. workbench_hotkey .. " or run ModEquip_Toggle in console")
end

function on_call(id: number, args: { any }, _ctx: any)
    if id == fn_toggle then
        set_panel_open(not panel_open)
        return if panel_open then "workbench open" else "workbench closed"
    elseif id == fn_open then
        set_panel_open(true)
        return "workbench open"
    elseif id == fn_close then
        set_panel_open(false)
        return "workbench closed"
    elseif id == fn_status then
        local m = current_model()
        if not m then
            return "no weapon model (0x14)"
        end
        local state = eq:compute_loadout_state(m)
        local slots = {}
        for s, mid in pairs(state.effective) do
            table.insert(slots, s .. "=" .. mid)
        end
        table.sort(slots)
        return string.format(
            "form=0x%08X mods=0x%X id=%s active=[%s] dmg=%.2f spr=%.2f rec=%.2f eq=%s",
            m.form, m.mods or 0, tostring(state.identity), table.concat(slots, ","),
            state.damage, state.spread, state.recoil, tostring(eq.active.equipment_applied)
        )
    elseif id == fn_give then
        local n = tonumber(args[1]) or 2
        return give_sample_parts(n)
    elseif id == fn_fixture then
        return run_test_fixture(if args[1] then tostring(args[1]) else nil)
    elseif id == fn_install then
        local slot_id = tostring(args[1] or "")
        local mod_id = tostring(args[2] or "")
        local ok, msg = do_install(slot_id, mod_id)
        return (if ok then "OK: " else "ERR: ") .. msg
    elseif id == fn_remove then
        local slot_id = tostring(args[1] or "")
        local ok, msg = do_remove(slot_id)
        return (if ok then "OK: " else "ERR: ") .. msg
    elseif id == fn_strip then
        local ok, msg = do_strip()
        return (if ok then "OK: " else "ERR: ") .. msg
    elseif id == fn_rebuild then
        eq:mark_dirty()
        eq:sync(current_model())
        refresh_ui(true)
        return "rebuilt visuals and equipment state"
    elseif id == fn_reg_slot then
        local sid = tostring(args[1] or "")
        local lbl = if args[2] then tostring(args[2]) else nil
        local ok, msg = register_custom_slot_and_demo(sid, lbl)
        return (if ok then "OK: " else "ERR: ") .. msg
    elseif id == fn_reg_mod then
        local mid = tostring(args[1] or "")
        local sid = tostring(args[2] or "")
        local name = tostring(args[3] or mid)
        local hex_str = tostring(args[4] or "")
        local fid = tonumber(hex_str)
        if not fid then
            fid = tonumber(hex_str, 16)
        end
        if not fid or fid <= 0 then
            return "ERR: invalid form_hex (expected e.g. 0x00022109)"
        end
        local dmg = tonumber(args[5]) or 1.0
        local spr = tonumber(args[6]) or 1.0
        local rec = tonumber(args[7]) or 1.0
        local ok, err = eq:register_custom_mod({
            id = mid,
            slot = sid,
            name = name,
            item = fid,
            asset = "assets/underbarrel_laser.glb",
            scale = 0.85,
            compatible_weapons = "any",
            stats = { damage = dmg, spread = spr, recoil = rec },
            description = "User-registered custom mod.",
        })
        if not ok then
            return "ERR: " .. tostring(err)
        end
        refresh_ui(true)
        return "OK: registered mod '" .. mid .. "' in slot '" .. sid .. "'"
    end
    return nil
end

function on_event_v02(kind: string, data: any)
    if kind == "input-action" and data.pressed and data.name == "modular_equip_toggle" then
        set_panel_open(not panel_open)
    end
end

function on_event_v03(ev: any)
    if ev.kind ~= "ui-menu" or ev.panel_key ~= "modular_equipment_workbench" or not panel then
        return
    end
    local wid, ekind = ev.widget_id, ev.event_kind
    if ekind == "panel-closed" then
        panel_open = false
        return
    elseif ekind == "tab-changed" and wid == "main_tabs" then
        active_tab = ev.int_value or 0
        refresh_ui(true)
        return
    elseif ekind == "list-selected" then
        if wid == "slot_list" and ev.text_value then
            selected_slot = ev.text_value
            ensure_valid_selection(current_model())
            refresh_ui(true)
        elseif (wid == "mod_list" or wid == "compat_list") and ev.text_value then
            local md = eq.mods[ev.text_value]
            if md then
                selected_slot = md.slot
            end
            selected_mod = ev.text_value
            refresh_ui(true)
        end
        return
    elseif ekind == "text-changed" or ekind == "text-submitted" then
        if wid == "custom_slot_input" and ev.text_value then
            custom_slot_draft = ev.text_value
        end
        return
    elseif ekind == "clicked" then
        if wid == "install_btn" then
            do_install(selected_slot, selected_mod)
        elseif wid == "remove_btn" then
            do_remove(selected_slot)
        elseif wid == "strip_btn" then
            do_strip()
        elseif wid == "rebuild_btn" then
            eq:mark_dirty()
            eq:sync(current_model())
            set_panel_open(false)
        elseif wid == "add_custom_slot_btn" then
            local ok, msg = register_custom_slot_and_demo(custom_slot_draft, nil)
            toast(msg)
        elseif wid == "give_samples_btn" then
            give_sample_parts(1)
        elseif wid == "close_btn_tab2" then
            set_panel_open(false)
        end
    end
end

function on_event(kind: string, data: any)
    if kind == "game-loaded" or kind == "new-game" then
        -- Never grant items on load; cleanly drop previous session visuals & restore per-save state.
        eq:teardown_visuals(true)
        eq:reload_from_storage()
        if panel_open then
            refresh_ui(true)
        end
        return
    elseif kind == "before-save" then
        -- State is already written eagerly on every install/uninstall; ensure custom defs are flushed too.
        eq:save_custom_definitions()
        return
    elseif kind == "equip" or kind == "unequip" then
        if data and data.actor == PLAYER then
            eq:invalidate_identity()
            if auto_apply_on_equip then
                eq:mark_dirty()
            end
        end
        return
    elseif kind == "item-removed" then
        if data and data.holder == PLAYER and eq.active.form and data.item == eq.active.form then
            eq:invalidate_identity()
            eq:mark_dirty()
        end
        return
    elseif kind ~= "tick" then
        return
    end

    local dt = math.clamp(data.dt or 0, 0, 0.1)
    local model = current_model()
    if auto_apply_on_equip or eq.dirty or next(eq.active.pending_binds) or eq.active.identity ~= nil then
        eq:sync(model, dt)
    end

    if panel_open then
        ui_poll_accum += dt
        if ui_poll_accum >= 0.25 then
            ui_poll_accum = 0.0
            refresh_ui(false)
        end
    end
end

function on_config_changed(_key: string)
    read_config()
end

function on_shutdown()
    -- Rely on automatic host owner-retirement cleanup for equipment, bindings,
    -- mesh handles, and UI panels instead of calling failing shutdown writes.
    eq:shutdown()
    panel = nil
    panel_open = false
end
