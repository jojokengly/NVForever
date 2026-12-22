-- Mojave A-Life Warfare v0.3.0 (API 0.4.1):
--   * Top-right Zone Control HUD & Capture Bar + Bottom-left S.T.A.L.K.E.R. Radio Ticker
--   * Mouse-clickable Modal Tactical PDA (modal = true, modal_input = true, allow_escape = true)
--   * Real weathered Military PDA bezel overlay (assets/pda_frame.png)
--   * Real 3D S.T.A.L.K.E.R. Tactical PDA hardware asset (assets/stalker_pda.glb in preview-3d)
--   * Live API 0.4.1 procedural_gfx graphical Mojave Warfare Map (all 33 zones, roads, squads, caravans, mutants, player)

WarfareUI = {}

local hud = {
    zone_bg = nil,
    zone_title = nil,
    zone_sub = nil,
    cap_track = nil,
    cap_fill = nil,
    cap_label = nil,

    radio_bg = nil,
    radio_hdr = nil,
    radio_lines = {},
    nameplates = {},
}

local pda = {
    panel = nil,
    visible = false,
    selected_zone = "camp_mccarran",
    selected_squad = nil,
    map_cx = 80.0,
    map_cy = 80.0,
    map_cursor_active = false,
    map_hover_label = "ARROWS:INSPECT",
    map_redraw_cd = 0.0,
    bezel_handle = nil,
    map_rect_handle = nil,
    map_border_handle = nil,
    map_title_handle = nil,
    map_tex = nil,
    topo_rgba = nil,
    pulse = 0,
}

-- Map world bounds (WastelandNV real coords -> 160x160 real topographic GPU texture)
local MAP_W = 160
local MAP_H = 160
local WORLD_MIN_X = -92000.0
local WORLD_MAX_X =  92000.0
local WORLD_MIN_Y = -112000.0
local WORLD_MAX_Y =  120000.0

local function world_to_map(pos)
    local nx = (pos.x - WORLD_MIN_X) / (WORLD_MAX_X - WORLD_MIN_X)
    local ny = (pos.y - WORLD_MIN_Y) / (WORLD_MAX_Y - WORLD_MIN_Y)
    local px = math.floor(math.max(6, math.min(MAP_W - 6, nx * (MAP_W - 12) + 6)))
    -- Invert Y so North (+Y) is at the top of the map
    local py = math.floor(math.max(12, math.min(MAP_H - 12, (1.0 - ny) * (MAP_H - 24) + 12)))
    return px, py
end

local function rgba8(col, alpha)
    return {
        r = math.floor((col.r or 0.7) * 255),
        g = math.floor((col.g or 0.7) * 255),
        b = math.floor((col.b or 0.7) * 255),
        a = alpha or 255,
    }
end

local HQ_TAGS = {
    camp_mccarran = "MCC",
    cottonwood_cove = "COT",
    south_vegas_ruins = "V3",
    ncrcf = "CF",
    hidden_valley = "HV",
    red_rock_canyon = "RRC",
    remnants_bunker = "ENC",
    primm = "PRM",
    novac = "NOV",
    goodsprings = "GS",
    helios_one = "HEL",
    nelson = "NEL",
}

local function sanitize_bitmap(s)
    -- bitmap_text supports A-Z, 0-9, space, /, -, :
    return string.gsub(string.upper(s or ""), "[^A-Z0-9 /%-:]", " ")
end

-- === LIVE PROCEDURAL MOJAVE TACTICAL MAP (API 0.4.1 nvf.procedural_gfx) ===

local function redraw_tactical_map()
    if not pda.visible or not pda.map_tex or not nvf or not nvf.procedural_gfx then
        return
    end
    local S = WarfareSim.state
    pda.pulse += 1
    local ops = {}

    -- Blit the REAL photorealistic Mojave Wasteland topographic satellite map (160x160, pre-decoded incrementally!)
    if WarfareTopo and WarfareTopo.RGBA then
        table.insert(ops, { op = "blit", dst_x = 0, dst_y = 0, src_width = MAP_W, src_height = MAP_H, pixels = WarfareTopo.RGBA })
    else
        table.insert(ops, { op = "clear", color = { r = 6, g = 15, b = 10, a = 255 } })
    end

    -- Header bar + compass
    table.insert(ops, { op = "fill_rect", x = 0, y = 0, width = MAP_W, height = 11, color = { r = 6, g = 18, b = 11, a = 220 } })
    table.insert(ops, { op = "bitmap_text", x = 4, y = 2, text = "MOJAVE-7 TOPO // " .. tostring(#WarfareData.ZONES), color = { r = 145, g = 250, b = 170, a = 255 }, scale = 1 })

    -- Draw all 33 Mojave zones colored by owning faction
    for _, zdef in ipairs(WarfareData.ZONES) do
        local z = S.zones[zdef.key]
        if z then
            local zx, zy = world_to_map(z.pos)
            local c = rgba8(WarfareData.faction_color(z.owner), 255)
            local rad = (z.kind == "hq") and 3 or 2
            table.insert(ops, { op = "fill_circle", cx = zx, cy = zy, radius = rad, color = c })
            if z.contested and (pda.pulse % 2 == 0) then
                table.insert(ops, { op = "stroke_circle", cx = zx, cy = zy, radius = rad + 3, color = { r = 255, g = 60, b = 50, a = 255 }, stroke_width = 1 })
            elseif z.key == pda.selected_zone then
                table.insert(ops, { op = "stroke_rect", x = zx - 5, y = zy - 5, width = 10, height = 10, color = { r = 255, g = 240, b = 120, a = 255 }, stroke_width = 1 })
            end
            local tag = HQ_TAGS[z.key]
            if tag then
                local tx = math.min(MAP_W - 22, zx + 4)
                local ty = math.max(12, zy - 3)
                table.insert(ops, { op = "bitmap_text", x = tx, y = ty, text = tag, color = { r = 190, g = 225, b = 195, a = 210 }, scale = 1 })
            end
        end
    end

    -- Draw live moving A-Life squads, directional route lines, skirmish pulses, supply caravans, and mutant packs!
    for _, sq in pairs(S.squads) do
        if sq.pos then
            local sx, sy = world_to_map(sq.pos)
            local c = rgba8(WarfareData.faction_color(sq.faction), 255)
            local dst = sq.target_zone and S.zones[sq.target_zone]
            if dst and dst.pos and sq.ai_state ~= "hold" and sq.faction ~= "wildlife" then
                local tx, ty = world_to_map(dst.pos)
                local lc = (sq.sim_kind == "caravan")
                    and { r = 210, g = 185, b = 65, a = 140 }
                    or { r = c.r, g = c.g, b = c.b, a = (sq.key == pda.selected_squad) and 230 or 110 }
                table.insert(ops, { op = "line", x0 = sx, y0 = sy, x1 = tx, y1 = ty, color = lc, thickness = 1 })
            end
            if sq.sim_kind == "caravan" then
                table.insert(ops, { op = "fill_rect", x = sx - 2, y = sy - 2, width = 4, height = 4, color = { r = 255, g = 225, b = 80, a = 255 } })
            elseif sq.faction == "wildlife" then
                table.insert(ops, { op = "fill_rect", x = sx - 1, y = sy - 1, width = 2, height = 2, color = { r = 135, g = 255, b = 85, a = 255 } })
            else
                table.insert(ops, { op = "fill_rect", x = sx - 1, y = sy - 1, width = 3, height = 3, color = c })
            end
            if sq.ai_state == "skirmish" and (pda.pulse % 2 == 0) then
                table.insert(ops, { op = "stroke_circle", cx = sx, cy = sy, radius = 4, color = { r = 255, g = 55, b = 45, a = 255 }, stroke_width = 1 })
            elseif sq.key == pda.selected_squad then
                table.insert(ops, { op = "stroke_rect", x = sx - 4, y = sy - 4, width = 8, height = 8, color = { r = 255, g = 255, b = 255, a = 255 }, stroke_width = 1 })
            end
        end
    end

    -- Draw live airborne Vertibirds as bright cyan/white diamond markers!
    if WarfareVertibird and WarfareVertibird.get_active then
        for _, vb in ipairs(WarfareVertibird.get_active()) do
            if vb.pos then
                local vx, vy = world_to_map(vb.pos)
                table.insert(ops, { op = "stroke_circle", cx = vx, cy = vy, radius = 4, color = { r = 245, g = 250, b = 255, a = 255 }, stroke_width = 1 })
                table.insert(ops, { op = "fill_rect", x = vx - 1, y = vy - 1, width = 3, height = 3, color = { r = 255, g = 235, b = 90, a = 255 } })
            end
        end
    end

    -- Draw Courier's live position crosshair
    if S.player_pos then
        local px, py = world_to_map(S.player_pos)
        local cyan = { r = 90, g = 245, b = 255, a = 255 }
        table.insert(ops, { op = "line", x0 = px - 4, y0 = py, x1 = px + 4, y1 = py, color = cyan, thickness = 1 })
        table.insert(ops, { op = "line", x0 = px, y0 = py - 4, x1 = px, y1 = py + 4, color = cyan, thickness = 1 })
    end

    -- Draw live interactive Map Inspector reticle (Arrow keys when PDA is open!)
    if pda.map_cursor_active then
        local cx, cy = math.floor(pda.map_cx), math.floor(pda.map_cy)
        local amb = { r = 255, g = 210, b = 75, a = 255 }
        table.insert(ops, { op = "stroke_circle", cx = cx, cy = cy, radius = 6, color = amb, stroke_width = 1 })
        table.insert(ops, { op = "line", x0 = cx - 9, y0 = cy, x1 = cx - 3, y1 = cy, color = amb, thickness = 1 })
        table.insert(ops, { op = "line", x0 = cx + 3, y0 = cy, x1 = cx + 9, y1 = cy, color = amb, thickness = 1 })
        table.insert(ops, { op = "line", x0 = cx, y0 = cy - 9, x1 = cx, y1 = cy - 3, color = amb, thickness = 1 })
        table.insert(ops, { op = "line", x0 = cx, y0 = cy + 3, x1 = cx, y1 = cy + 9, color = amb, thickness = 1 })
    end

    -- Compact live inspector footer (shows hovered/selected contact or controls!)
    table.insert(ops, { op = "fill_rect", x = 0, y = MAP_H - 11, width = MAP_W, height = 11, color = { r = 6, g = 18, b = 11, a = 235 } })
    local foot = sanitize_bitmap(pda.map_hover_label or "ARROWS:INSPECT")
    if #foot > 25 then foot = string.sub(foot, 1, 25) end
    table.insert(ops, { op = "bitmap_text", x = 3, y = MAP_H - 9, text = foot, color = { r = 245, g = 230, b = 135, a = 255 }, scale = 1 })

    pcall(nvf.procedural_gfx.draw_canvas_ops, pda.map_tex, ops)
end

local function inspect_at_map_cursor()
    local S = WarfareSim.state
    local cx, cy = pda.map_cx, pda.map_cy
    local best_kind, best_obj, best_d = nil, nil, 12.0

    -- Check airborne Vertibirds first
    if WarfareVertibird and WarfareVertibird.get_active then
        for _, vb in ipairs(WarfareVertibird.get_active()) do
            if vb.pos then
                local vx, vy = world_to_map(vb.pos)
                local d = math.sqrt((vx - cx) ^ 2 + (vy - cy) ^ 2)
                if d < best_d then best_d = d; best_kind = "vb"; best_obj = vb end
            end
        end
    end
    -- Check squads, caravans & wildlife
    for _, sq in pairs(S.squads) do
        if sq.pos then
            local sx, sy = world_to_map(sq.pos)
            local d = math.sqrt((sx - cx) ^ 2 + (sy - cy) ^ 2)
            if d < best_d then best_d = d; best_kind = "squad"; best_obj = sq end
        end
    end
    -- Check all 36 zones
    for _, zdef in ipairs(WarfareData.ZONES) do
        local z = S.zones[zdef.key]
        if z and z.pos then
            local zx, zy = world_to_map(z.pos)
            local d = math.sqrt((zx - cx) ^ 2 + (zy - cy) ^ 2)
            if d < best_d then best_d = d; best_kind = "zone"; best_obj = z end
        end
    end

    if best_kind == "zone" and best_obj then
        local z = best_obj
        pda.selected_zone = z.key
        pda.map_hover_label = string.format("%s %s %d/%d", WarfareData.faction_short(z.owner), z.name, z.garrison, z.max_garrison)
        if pda.panel then
            local msg = string.format(
                "%s | Owner: %s | Garrison: %d/%d | Defense: %.2fx | %s",
                z.name, WarfareData.faction_short(z.owner), z.garrison, z.max_garrison, z.defense,
                z.contested and "CONTESTED!" or ((z.owner ~= "neutral" and z.supplied == false) and "CUT OFF" or "Supplied")
            )
            ui_menus.set_widget_value(pda.panel, "zone_detail", { kind = "text", value = msg })
        end
    elseif best_kind == "squad" and best_obj then
        local sq = best_obj
        pda.selected_squad = sq.key
        local dst = sq.target_zone and S.zones[sq.target_zone]
        local tag = (sq.sim_kind == "caravan") and "CARAVAN" or string.upper(sq.ai_state or sq.mission or "SQUAD")
        pda.map_hover_label = string.format("%s %s %d/%d", WarfareData.faction_short(sq.faction), tag, sq.strength, sq.max_strength)
        if pda.panel then
            local lead = (sq.roster and sq.roster[1]) and sq.roster[1].name or "Unknown"
            local detail = string.format(
                "%s [%s] | Str %d/%d | Lead: %s | Dest: %s | %s",
                sq.label, string.upper(sq.ai_state or "TRAVEL"), sq.strength, sq.max_strength, lead,
                dst and dst.name or sq.target_zone, sq.online and "LIVE NEAR YOU" or "Offline A-Life"
            )
            ui_menus.set_widget_value(pda.panel, "zone_detail", { kind = "text", value = detail })
            ui_menus.set_widget_value(pda.panel, "squad_detail", { kind = "text", value = detail })
        end
    elseif best_kind == "vb" and best_obj then
        local vb = best_obj
        pda.map_hover_label = string.format("%s VERTIBIRD %s", WarfareData.faction_short(vb.faction), string.upper(vb.phase or "AIR"))
        if pda.panel then
            local detail = string.format("[%s] Airborne Vertibird Gunship | Phase: %s | HP: %d/350", WarfareData.faction_short(vb.faction), string.upper(vb.phase or "AIR"), vb.hp or 350)
            ui_menus.set_widget_value(pda.panel, "zone_detail", { kind = "text", value = detail })
        end
    else
        pda.map_hover_label = "ARROWS:INSPECT CONTACT"
    end
end

function WarfareUI.is_pda_open()
    return pda.visible == true
end

function WarfareUI.move_map_cursor(dx, dy, dt)
    if not pda.visible then return end
    pda.map_cursor_active = true
    local spd = 62.0 * math.min(dt or 0.016, 0.1)
    pda.map_cx = math.max(6.0, math.min(MAP_W - 6.0, pda.map_cx + dx * spd))
    pda.map_cy = math.max(12.0, math.min(MAP_H - 12.0, pda.map_cy + dy * spd))
    pda.map_redraw_cd -= (dt or 0.016)
    if pda.map_redraw_cd <= 0.0 then
        pda.map_redraw_cd = 0.08
        inspect_at_map_cursor()
        redraw_tactical_map()
    end
end

local function show_pda_visual_shell(show)
    if show then
        if not pda.bezel_handle then
            -- Photorealistic weathered S.T.A.L.K.E.R. ruggedized PDA chassis (1344x756 alpha-cutout PNG)
            pda.bezel_handle = hud_overlay.draw_image({
                asset = "assets/pda_frame.png",
                x = 0.12,
                y = 0.06,
                w = 0.76,
                h = 0.88,
                tint = { r = 1.0, g = 1.0, b = 1.0, a = 1.0 },
                z_order = 30,
            })
        end
        if not pda.map_rect_handle and nvf and nvf.procedural_gfx then
            if not pda.map_tex then
                local tex = nvf.procedural_gfx.create_dynamic_texture(MAP_W, MAP_H)
                pda.map_tex = tex
            end
            -- Snug 1:1 tactical map viewport tucked 100% INSIDE the 16:9 PDA glass screen (0.265..0.735 on ultrawide!)
            pda.map_rect_handle = hud_overlay.draw_rect({
                x = 0.274,
                y = 0.200,
                w = 0.222,
                h = 0.602,
                fill = { r = 0.02, g = 0.06, b = 0.04, a = 1.0 },
                border_color = { r = 0.20, g = 0.54, b = 0.32, a = 0.85 },
                border_width = 1.0,
                z_order = 33,
            })
            if pda.map_rect_handle and pda.map_tex then
                pcall(nvf.procedural_gfx.bind_dynamic_texture, "hud_element", mod_scope.token(pda.map_rect_handle), pda.map_tex)
            end
        end
        redraw_tactical_map()
    else
        if pda.bezel_handle then pcall(mod_scope.release_handle, pda.bezel_handle); pda.bezel_handle = nil end
        if pda.map_rect_handle then pcall(mod_scope.release_handle, pda.map_rect_handle); pda.map_rect_handle = nil end
        if pda.map_border_handle then pcall(mod_scope.release_handle, pda.map_border_handle); pda.map_border_handle = nil end
        if pda.map_title_handle then pcall(mod_scope.release_handle, pda.map_title_handle); pda.map_title_handle = nil end
    end
end

-- === COMPACT GAMEPLAY HUD ===

function WarfareUI.init_hud()
    hud.zone_bg = hud_overlay.draw_rect({
        x = 0.72,
        y = 0.22,
        w = 0.26,
        h = 0.128,
        fill = { r = 0.05, g = 0.07, b = 0.09, a = 0.84 },
        border_color = { r = 0.92, g = 0.68, b = 0.22, a = 0.90 },
        border_width = 1.5,
        z_order = 10,
    })

    hud.zone_title = hud_overlay.draw_text({
        x = 0.732,
        y = 0.230,
        text = "MOJAVE A-LIFE WARFARE v0.3",
        font_size = 14.0,
        color = { r = 1.0, g = 0.82, b = 0.32, a = 1.0 },
        shadow = true,
        z_order = 11,
    })

    hud.zone_sub = hud_overlay.draw_text({
        x = 0.732,
        y = 0.258,
        text = "Scanning wasteland sectors...",
        font_size = 12.0,
        color = { r = 0.90, g = 0.94, b = 0.98, a = 1.0 },
        shadow = true,
        z_order = 11,
    })

    hud.cap_track = hud_overlay.draw_rect({
        x = 0.732,
        y = 0.290,
        w = 0.236,
        h = 0.014,
        fill = { r = 0.16, g = 0.18, b = 0.22, a = 0.90 },
        border_color = { r = 0.45, g = 0.48, b = 0.52, a = 0.75 },
        border_width = 1.0,
        z_order = 11,
    })

    hud.cap_fill = hud_overlay.draw_rect({
        x = 0.732,
        y = 0.290,
        w = 0.002,
        h = 0.014,
        fill = { r = 0.35, g = 0.90, b = 0.45, a = 0.95 },
        z_order = 12,
    })

    hud.cap_label = hud_overlay.draw_text({
        x = 0.732,
        y = 0.310,
        text = "[F7] PDA | [F6] Escort | [F9] Strike",
        font_size = 10.5,
        color = { r = 0.74, g = 0.78, b = 0.84, a = 0.95 },
        shadow = true,
        z_order = 11,
    })

    hud.radio_bg = hud_overlay.draw_rect({
        x = 0.02,
        y = 0.78,
        w = 0.46,
        h = 0.125,
        fill = { r = 0.04, g = 0.06, b = 0.08, a = 0.78 },
        border_color = { r = 0.38, g = 0.58, b = 0.44, a = 0.85 },
        border_width = 1.5,
        z_order = 10,
    })

    hud.radio_hdr = hud_overlay.draw_text({
        x = 0.030,
        y = 0.788,
        text = "PDA WASTELAND NETWORK // A-LIFE FEED",
        font_size = 12.5,
        color = { r = 0.46, g = 0.95, b = 0.62, a = 1.0 },
        shadow = true,
        z_order = 11,
    })

    local line_y = { 0.816, 0.844, 0.872 }
    for i, yp in ipairs(line_y) do
        hud.radio_lines[i] = hud_overlay.draw_text({
            x = 0.030,
            y = yp,
            text = "",
            font_size = 11.5,
            color = { r = 0.86, g = 0.90, b = 0.94, a = 1.0 },
            shadow = true,
            z_order = 11,
        })
    end

    -- 6 pooled live 3D->2D tactical nameplates above nearby named A-Life soldiers!
    for i = 1, 6 do
        hud.nameplates[i] = hud_overlay.draw_text({
            x = -1.0,
            y = -1.0,
            text = "",
            font_size = 11.0,
            color = { r = 1.0, g = 1.0, b = 1.0, a = 0.95 },
            shadow = true,
            z_order = 8,
        })
    end
end

function WarfareUI.update_hud()
    local S = WarfareSim.state
    if not S.initialized then return end

    local z = S.zones[S.active_zone_key or S.nearest_zone_key]
    if z then
        local owner_col = WarfareData.faction_color(z.owner)
        local owner_tag = WarfareData.faction_short(z.owner)
        local in_zone = (S.active_zone_key ~= nil)
        local title_txt = in_zone
            and string.format("%s [%s]", string.upper(z.name), owner_tag)
            or string.format("NEAR: %s [%s]", string.upper(z.name), owner_tag)

        hud_overlay.update_text(hud.zone_title, {
            x = 0.732,
            y = 0.230,
            text = title_txt,
            font_size = 14.0,
            color = owner_col,
            shadow = true,
            z_order = 11,
        })

        local sq_total, sq_online, car_n, wild_n, live_actors = 0, 0, 0, 0, 0
        for _, sq in pairs(S.squads) do
            sq_total += 1
            if sq.online then
                sq_online += 1
                if sq.roster then
                    for _, m in ipairs(sq.roster) do
                        if m.alive and m.ref then live_actors += 1 end
                    end
                end
            end
            if sq.sim_kind == "caravan" then car_n += 1 end
            if sq.faction == "wildlife" then wild_n += 1 end
        end
        for _, zn in pairs(S.zones) do
            if zn.garrison_online and zn.garrison_roster then
                for _, m in ipairs(zn.garrison_roster) do
                    if m.alive and m.ref then live_actors += 1 end
                end
            end
        end

        local sub_txt = in_zone
            and string.format("Gar: %d/%d | Live NPCs: %d | Squads: %d (%d near)", z.garrison, z.max_garrison, live_actors, sq_total, sq_online)
            or string.format("Dist: %.0fu | Live NPCs: %d | Squads: %d (Car:%d Mut:%d)", S.nearest_zone_dist, live_actors, sq_total, car_n, wild_n)

        hud_overlay.update_text(hud.zone_sub, {
            x = 0.732,
            y = 0.258,
            text = sub_txt,
            font_size = 11.5,
            color = { r = 0.90, g = 0.94, b = 0.98, a = 1.0 },
            shadow = true,
            z_order = 11,
        })

        local pct = math.max(0.0, math.min(1.0, z.capture_progress or 0.0))
        local fill_col = z.capture_faction and WarfareData.faction_color(z.capture_faction) or owner_col
        hud_overlay.update_rect(hud.cap_fill, {
            x = 0.732,
            y = 0.290,
            w = math.max(0.002, 0.236 * pct),
            h = 0.014,
            fill = fill_col,
            z_order = 12,
        })

        local cap_txt = "[F7] PDA | [F6] Escort | [F9] Strike | " .. string.upper(S.player_faction)
        if S.player_faction ~= "none" and S.factions[S.player_faction] then
            cap_txt = cap_txt .. string.format(" (%d MP)", S.factions[S.player_faction].manpower)
        end
        if #S.strikes > 0 then
            cap_txt = "ARTILLERY BARRAGE INBOUND!"
        elseif pct > 0.01 and z.capture_faction then
            cap_txt = string.format("CAPTURING FOR %s: %d%%", WarfareData.faction_short(z.capture_faction), math.floor(pct * 100))
        elseif z.contested then
            cap_txt = "SECTOR CONTESTED — FIREFIGHT ACTIVE!"
        end

        hud_overlay.update_text(hud.cap_label, {
            x = 0.732,
            y = 0.310,
            text = cap_txt,
            font_size = 10.8,
            color = (z.contested or #S.strikes > 0) and { r = 1.0, g = 0.42, b = 0.32, a = 1.0 } or { r = 0.74, g = 0.78, b = 0.84, a = 0.95 },
            shadow = true,
            z_order = 11,
        })
    end

    local line_y = { 0.816, 0.844, 0.872 }
    for i = 1, 3 do
        local entry = S.hud_ticker_enabled and S.radio_feed[i] or nil
        hud_overlay.update_text(hud.radio_lines[i], {
            x = 0.030,
            y = line_y[i],
            text = entry and entry.text or "",
            font_size = 11.5,
            color = entry and entry.color or { r = 0.65, g = 0.70, b = 0.74, a = 0.8 },
            shadow = true,
            z_order = 11,
        })
    end

    -- Project live tactical nameplates over up to 6 nearby named A-Life soldiers when PDA is closed!
    if hud_overlay.world_to_screen then
        local shown = 0
        if not pda.visible then
            local function try_plate(m, fid, state_tag)
                if shown >= 6 or not m.alive or not m.ref or not m.name then return end
                local ok_p, p = pcall(actors.get_position, m.ref)
                if not ok_p or not p then return end
                local dx, dy = p.x - S.player_pos.x, p.y - S.player_pos.y
                if dx * dx + dy * dy > 1600.0 * 1600.0 then return end
                local sp = hud_overlay.world_to_screen({ x = p.x, y = p.y, z = p.z + 132.0 })
                if sp and sp.on_screen and sp.x > 0.05 and sp.x < 0.95 and sp.y > 0.05 and sp.y < 0.88 then
                    shown += 1
                    local col = WarfareData.faction_color(fid)
                    hud_overlay.update_text(hud.nameplates[shown], {
                        x = sp.x - 0.04,
                        y = sp.y,
                        text = string.format("%s [%s] %s", m.name, WarfareData.faction_short(fid), state_tag),
                        font_size = 11.0,
                        color = col,
                        shadow = true,
                        z_order = 8,
                    })
                end
            end
            for _, sq in pairs(S.squads) do
                if sq.online and sq.roster then
                    local st = string.upper(sq.ai_state or sq.mission or "PATROL")
                    for _, m in ipairs(sq.roster) do try_plate(m, sq.faction, st) end
                end
            end
            for _, zn in pairs(S.zones) do
                if zn.garrison_online and zn.garrison_roster then
                    for _, m in ipairs(zn.garrison_roster) do try_plate(m, zn.owner, m.job or "GUARD") end
                end
            end
        end
        for i = shown + 1, 6 do
            if hud.nameplates[i] then
                hud_overlay.update_text(hud.nameplates[i], { x = -1.0, y = -1.0, text = "", font_size = 11.0, color = { r = 1, g = 1, b = 1, a = 0 }, z_order = 8 })
            end
        end
    end
end

-- === MOUSE-CLICKABLE MODAL S.T.A.L.K.E.R. TACTICAL PDA (ui_menus) ===

local function build_zone_items()
    local S = WarfareSim.state
    local items = {}
    for _, zdef in ipairs(WarfareData.ZONES) do
        local z = S.zones[zdef.key]
        if z then
            local badge = WarfareData.faction_short(z.owner)
            if z.contested then badge = badge .. " !"
            elseif z.owner ~= "neutral" and z.supplied == false then badge = badge .. " [CUT]" end
            local kind_str = WarfareData.RESOURCE_ZONES[z.key] and "RESOURCE" or string.upper(z.kind)
            table.insert(items, {
                id = z.key,
                label = z.name,
                sublabel = string.format("%s | Garrison %d/%d | Income +%d", kind_str, z.garrison, z.max_garrison, z.income),
                badge = badge,
            })
        end
    end
    return items
end

local function build_squad_items()
    local S = WarfareSim.state
    local items = {}
    for _, sq in pairs(S.squads) do
        local orig = S.zones[sq.origin_zone]
        local dst = S.zones[sq.target_zone]
        local tag = sq.online and "ONLINE" or "OFFLINE"
        if sq.sim_kind == "caravan" then tag = "CARAVAN:" .. tag
        elseif sq.faction == "wildlife" then tag = "MUTANT:" .. tag end
        local lead = (sq.roster and sq.roster[1]) and (" | Lead: " .. sq.roster[1].name) or ""
        local ai_st = sq.online and (" [" .. string.upper(sq.ai_state or "TRAVEL") .. "]") or ""
        table.insert(items, {
            id = sq.key,
            label = sq.label .. ai_st,
            sublabel = string.format(
                "%s -> %s | %s | Str %d/%d%s",
                orig and orig.name or sq.origin_zone,
                dst and dst.name or sq.target_zone,
                string.upper(sq.mission),
                sq.strength,
                sq.max_strength,
                lead
            ),
            badge = tag,
        })
    end
    if #items == 0 then
        table.insert(items, {
            id = "none",
            label = "No A-Life squads currently in transit",
            sublabel = "Factions & wildlife will dispatch on the next strategic tick.",
            badge = "IDLE",
        })
    end
    return items
end

local function format_faction_scoreboard()
    local S = WarfareSim.state
    local lines = {}
    for _, fid in ipairs(WarfareData.FACTION_ORDER) do
        local fd = WarfareData.FACTIONS[fid]
        local fs = S.factions[fid]
        table.insert(lines, string.format(
            "%-8s | Zones: %2d | MP: %4d | Captures: %2d | Kills: %3d",
            fd.short, fs.zones_held, fs.manpower, fs.captures, fs.kills
        ))
    end
    table.insert(lines, "")
    table.insert(lines, string.format(
        "Courier: %s (%s, %d Rep) | Kills: %d | Caravans: %d/%d",
        string.upper(S.player_faction), WarfareSim.get_player_rank and WarfareSim.get_player_rank() or "Recruit",
        S.player_rep or 0, S.player_kills, S.caravans_delivered, S.caravans_raided
    ))
    return table.concat(lines, "\n")
end

function WarfareUI.init_pda()
    -- Positioned on the right half of the ruggedized PDA bezel (left half holds the live procedural Mojave map!)
    -- modal = true + modal_input = true unlocks the mouse cursor so EVERY button/tab/list is clickable!
    local p, err = ui_menus.create_panel({
        panel_key = "mojave_warfare_pda",
        title = "MOJAVE-7 TACTICAL PDA  //  A-LIFE WARFARE OS",
        x = 0.502,
        y = 0.200,
        w = 0.224,
        h = 0.602,
        modal = true,
        modal_input = true,
        allow_escape = true,
        layout = "grid",
        grid_columns = 2,
        bg_color = { r = 0.03, g = 0.06, b = 0.04, a = 0.92 },
        border_color = { r = 0.22, g = 0.58, b = 0.34, a = 0.90 },
        accent_color = { r = 0.92, g = 0.68, b = 0.20, a = 1.0 },
        visible = false,
    })
    if not p then
        log.warn("mojave-warfare: create_panel failed: " .. tostring(err and err.message))
        return
    end
    pda.panel = p

    ui_menus.upsert_widget(p, {
        widget_id = "pda_tabs",
        kind = "tabs",
        order = 0,
        grid_span = 2,
        labels = { "Zones & Strikes", "Factions & Support", "A-Life Tracker", "PDA Hardware" },
        active_index = 0,
    })

    -- Tab 0: Territory Zones & Direct Orders
    ui_menus.upsert_widget(p, {
        widget_id = "zone_list",
        kind = "scroll-list",
        parent_tab = 0,
        order = 10,
        grid_span = 2,
        max_height_px = 260.0,
        selected_id = pda.selected_zone,
        items = {},
    })

    ui_menus.upsert_widget(p, {
        widget_id = "zone_detail",
        kind = "label",
        parent_tab = 0,
        order = 20,
        grid_span = 2,
        text = "Click any Mojave zone above to highlight it on the tactical map and issue orders.",
        font_size = 12.5,
        color = { r = 0.56, g = 0.95, b = 0.66, a = 1.0 },
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_launch_raid",
        kind = "button",
        parent_tab = 0,
        order = 30,
        grid_span = 1,
        label = "LAUNCH ASSAULT",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_strike_zone",
        kind = "button",
        parent_tab = 0,
        order = 31,
        grid_span = 1,
        label = "ARTILLERY STRIKE (45 MP)",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_send_caravan",
        kind = "button",
        parent_tab = 0,
        order = 32,
        grid_span = 1,
        label = "DISPATCH SUPPLY CARAVAN",
        enabled = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_contract",
        kind = "button",
        parent_tab = 0,
        order = 34,
        grid_span = 2,
        label = "ACCEPT WARFARE CONTRACT (+1500 CAPS / +50 MP)",
        enabled = true,
        accent = true,
    })

    -- Tab 1: Factions, Allegiance & Commander Support
    ui_menus.upsert_widget(p, {
        widget_id = "faction_board",
        kind = "label",
        parent_tab = 1,
        order = 10,
        grid_span = 2,
        text = format_faction_scoreboard(),
        font_size = 12.5,
        color = { r = 0.85, g = 0.96, b = 0.88, a = 1.0 },
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_call_escort",
        kind = "button",
        parent_tab = 1,
        order = 15,
        grid_span = 1,
        label = "CALL ESCORT SQUAD (35 MP)",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_call_strike_ahead",
        kind = "button",
        parent_tab = 1,
        order = 16,
        grid_span = 1,
        label = "ARTILLERY FLARE AHEAD (45 MP)",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_call_assault",
        kind = "button",
        parent_tab = 1,
        order = 17,
        grid_span = 1,
        label = "CALL VERTIBIRD AIR-DROP (50 MP)",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_issue_kit",
        kind = "button",
        parent_tab = 1,
        order = 18,
        grid_span = 1,
        label = "ISSUE FACTION COMBAT KIT",
        enabled = true,
        accent = true,
    })

    local join_order = 20
    for _, fid in ipairs(WarfareData.FACTION_ORDER) do
        local fd = WarfareData.FACTIONS[fid]
        ui_menus.upsert_widget(p, {
            widget_id = "btn_join_" .. fid,
            kind = "button",
            parent_tab = 1,
            order = join_order,
            grid_span = 1,
            label = "Join " .. fd.name,
            enabled = true,
        })
        join_order += 1
    end

    ui_menus.upsert_widget(p, {
        widget_id = "btn_join_none",
        kind = "button",
        parent_tab = 1,
        order = join_order,
        grid_span = 2,
        label = "Go Freelancer (Neutral)",
        enabled = true,
    })

    -- Tab 2: Active A-Life Squads, Caravans & Wildlife Packs + Direct Squad Command!
    ui_menus.upsert_widget(p, {
        widget_id = "squad_list",
        kind = "scroll-list",
        parent_tab = 2,
        order = 10,
        grid_span = 2,
        max_height_px = 210.0,
        selected_id = pda.selected_squad,
        items = {},
    })

    ui_menus.upsert_widget(p, {
        widget_id = "squad_detail",
        kind = "label",
        parent_tab = 2,
        order = 15,
        grid_span = 2,
        text = "Click a squad above (or use Arrow Keys on the map) to inspect its roster, route & status.",
        font_size = 12.0,
        color = { r = 0.62, g = 0.94, b = 0.72, a = 1.0 },
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_sq_redirect",
        kind = "button",
        parent_tab = 2,
        order = 20,
        grid_span = 2,
        label = "REDIRECT SQUAD -> SELECTED ZONE",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_sq_hold",
        kind = "button",
        parent_tab = 2,
        order = 21,
        grid_span = 1,
        label = "ORDER: HOLD POSITION",
        enabled = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_sq_follow",
        kind = "button",
        parent_tab = 2,
        order = 22,
        grid_span = 1,
        label = "ORDER: CONVERGE ON ME",
        enabled = true,
    })

    -- Tab 3: Real 3D S.T.A.L.K.E.R. PDA Hardware Model & Settings
    ui_menus.upsert_widget(p, {
        widget_id = "pda_3d_preview",
        kind = "preview-3d",
        parent_tab = 3,
        order = 5,
        grid_span = 2,
        asset_path = "assets/stalker_pda.glb",
        width_px = 420,
        height_px = 210,
        yaw_deg = 22.0,
        pitch_deg = 12.0,
        zoom = 1.25,
        auto_spin_deg_per_sec = 20.0,
        bg_color = { r = 0.03, g = 0.06, b = 0.04, a = 1.0 },
    })

    ui_menus.upsert_widget(p, {
        widget_id = "tempo_slider",
        kind = "slider",
        parent_tab = 3,
        order = 10,
        grid_span = 2,
        label = "War Simulation Tempo (0.5x - 3.0x)",
        min = 0.5,
        max = 3.0,
        value = WarfareSim.state.sim_tempo,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "ticker_toggle",
        kind = "toggle",
        parent_tab = 3,
        order = 20,
        grid_span = 1,
        label = "Show Radio Ticker on HUD",
        checked = WarfareSim.state.hud_ticker_enabled,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "wildlife_toggle",
        kind = "toggle",
        parent_tab = 3,
        order = 21,
        grid_span = 1,
        label = "Enable Mutant & Wildlife Packs",
        checked = WarfareSim.state.wildlife_enabled,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_spawn_wildlife",
        kind = "button",
        parent_tab = 3,
        order = 25,
        grid_span = 2,
        label = "SPAWN ROAMING MUTANT PACK NOW",
        enabled = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_reset_war",
        kind = "button",
        parent_tab = 3,
        order = 30,
        grid_span = 1,
        label = "RESET ENTIRE MOJAVE WAR",
        enabled = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "btn_close_pda",
        kind = "button",
        parent_tab = 3,
        order = 31,
        grid_span = 1,
        label = "STOW PDA [F7]",
        enabled = true,
        accent = true,
    })
end

function WarfareUI.refresh_pda(full)
    if not pda.panel or not pda.visible then return end
    redraw_tactical_map()
    ui_menus.set_widget_value(pda.panel, "faction_board", {
        kind = "text",
        value = format_faction_scoreboard(),
    })
    if full then
        ui_menus.upsert_widget(pda.panel, {
            widget_id = "zone_list",
            kind = "scroll-list",
            parent_tab = 0,
            order = 10,
            grid_span = 2,
            max_height_px = 260.0,
            selected_id = pda.selected_zone,
            items = build_zone_items(),
        })
        ui_menus.upsert_widget(pda.panel, {
            widget_id = "squad_list",
            kind = "scroll-list",
            parent_tab = 2,
            order = 10,
            grid_span = 2,
            max_height_px = 240.0,
            selected_id = pda.selected_squad,
            items = build_squad_items(),
        })
    end
end

function WarfareUI.toggle_pda()
    if not pda.panel then return false end
    pda.visible = not pda.visible
    pcall(ui_menus.set_panel_visible, pda.panel, pda.visible)
    show_pda_visual_shell(pda.visible)
    if pda.visible then WarfareUI.refresh_pda(true) end
    return pda.visible
end

function WarfareUI.on_ui_event(ev)
    if not pda.panel then return end
    local S = WarfareSim.state
    if ev.event_kind == "list-selected" and ev.widget_id == "zone_list" and ev.text_value then
        pda.selected_zone = ev.text_value
        local z = S.zones[pda.selected_zone]
        if z then
            local zx, zy = world_to_map(z.pos)
            pda.map_cx, pda.map_cy = zx, zy
            pda.map_cursor_active = true
            pda.map_hover_label = string.format("%s %s %d/%d", WarfareData.faction_short(z.owner), z.name, z.garrison, z.max_garrison)
            local msg = string.format(
                "%s | Owner: %s | Garrison: %d/%d | Defense: %.2fx | Links: %s",
                z.name, WarfareData.faction_short(z.owner), z.garrison, z.max_garrison, z.defense, table.concat(z.neighbors, ", ")
            )
            ui_menus.set_widget_value(pda.panel, "zone_detail", { kind = "text", value = msg })
        end
        redraw_tactical_map()
    elseif ev.event_kind == "list-selected" and ev.widget_id == "squad_list" and ev.text_value then
        pda.selected_squad = ev.text_value
        local sq = S.squads[pda.selected_squad]
        if sq and sq.pos then
            local sx, sy = world_to_map(sq.pos)
            pda.map_cx, pda.map_cy = sx, sy
            pda.map_cursor_active = true
            local dst = sq.target_zone and S.zones[sq.target_zone]
            local lead = (sq.roster and sq.roster[1]) and sq.roster[1].name or "Unknown"
            pda.map_hover_label = string.format("%s %s %d/%d", WarfareData.faction_short(sq.faction), string.upper(sq.ai_state or sq.mission), sq.strength, sq.max_strength)
            local detail = string.format(
                "%s [%s] | Str %d/%d | Lead: %s | Dest: %s | %s",
                sq.label, string.upper(sq.ai_state or "TRAVEL"), sq.strength, sq.max_strength, lead,
                dst and dst.name or sq.target_zone, sq.online and "LIVE NEAR YOU" or "Offline A-Life"
            )
            ui_menus.set_widget_value(pda.panel, "squad_detail", { kind = "text", value = detail })
        end
        redraw_tactical_map()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_sq_redirect" then
        if pda.selected_squad and pda.selected_zone then
            WarfareSim.command_squad(pda.selected_squad, "redirect", pda.selected_zone)
            WarfareUI.refresh_pda(true)
        end
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_sq_hold" then
        if pda.selected_squad then
            WarfareSim.command_squad(pda.selected_squad, "hold", nil)
            WarfareUI.refresh_pda(true)
        end
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_sq_follow" then
        if pda.selected_squad then
            WarfareSim.command_squad(pda.selected_squad, "follow", nil)
            WarfareUI.refresh_pda(true)
        end
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_launch_raid" then
        local fid = (S.player_faction ~= "none") and S.player_faction or "ncr"
        local fd, fs = WarfareData.FACTIONS[fid], S.factions[fid]
        local dst = S.zones[pda.selected_zone]
        if dst and fd and fs then
            if fs.manpower < fd.squad_cost then
                WarfareSim.push_radio(string.format("[%s] Need %d MP to launch assault (have %d).", fd.short, fd.squad_cost, fs.manpower), fid)
            else
                local orig_key = fd.hq
                for _, nk in ipairs(dst.neighbors) do
                    if S.zones[nk] and S.zones[nk].owner == fid then orig_key = nk break end
                end
                if WarfareSim.dispatch_squad(fid, orig_key, dst.key, "assault", 4) then
                    fs.manpower -= fd.squad_cost
                end
            end
            WarfareUI.refresh_pda(true)
        end
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_strike_zone" then
        local dst = S.zones[pda.selected_zone]
        if dst then
            WarfareSim.call_artillery_strike(dst.pos)
            WarfareUI.refresh_pda(false)
        end
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_send_caravan" then
        local fid = (S.player_faction ~= "none") and S.player_faction or "ncr"
        local fd, fs = WarfareData.FACTIONS[fid], S.factions[fid]
        local dst = S.zones[pda.selected_zone]
        if dst and fd and fs then
            if fs.manpower < WarfareData.CARAVAN_COST then
                WarfareSim.push_radio(string.format("[%s] Need %d MP for caravan (have %d).", fd.short, WarfareData.CARAVAN_COST, fs.manpower), fid)
            elseif fd.hq ~= dst.key then
                if WarfareSim.dispatch_caravan(fid, fd.hq, dst.key) then
                    fs.manpower -= WarfareData.CARAVAN_COST
                end
            end
            WarfareUI.refresh_pda(true)
        end
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_contract" then
        WarfareSim.accept_contract()
        WarfareUI.refresh_pda(false)
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_flashpoint" then
        WarfareSim.trigger_flashpoint()
        WarfareUI.refresh_pda()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_call_escort" then
        WarfareSim.call_reinforcements("escort")
        WarfareUI.refresh_pda()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_call_assault" then
        WarfareSim.launch_vertibird(nil, nil, nil, false)
        WarfareUI.refresh_pda()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_issue_kit" then
        WarfareSim.issue_faction_kit(nil)
        WarfareUI.refresh_pda()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_call_strike_ahead" then
        WarfareSim.call_artillery_strike(nil)
        WarfareUI.refresh_pda()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_spawn_wildlife" then
        WarfareSim.dispatch_wildlife_pack(nil)
        WarfareUI.refresh_pda()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_reset_war" then
        WarfareSim.reset(true)
        WarfareUI.refresh_pda()
    elseif ev.event_kind == "clicked" and ev.widget_id == "btn_close_pda" then
        WarfareUI.toggle_pda()
    elseif ev.event_kind == "slider-changed" and ev.widget_id == "tempo_slider" then
        S.sim_tempo = math.max(0.5, math.min(3.0, ev.float_value or 1.0))
    elseif ev.event_kind == "toggle-changed" and ev.widget_id == "ticker_toggle" then
        S.hud_ticker_enabled = (ev.int_value ~= 0)
    elseif ev.event_kind == "toggle-changed" and ev.widget_id == "wildlife_toggle" then
        S.wildlife_enabled = (ev.int_value ~= 0)
    elseif ev.event_kind == "clicked" and ev.widget_id and string.sub(ev.widget_id, 1, 9) == "btn_join_" then
        local fid = string.sub(ev.widget_id, 10)
        WarfareSim.set_player_faction(fid)
        WarfareUI.refresh_pda()
    end
end
