--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Original dual-render optic for the 0.3.1 Luau host with the expansion API.
-- Mesh and camera use the same game-space rotation (+Y forward, +Z up).
local PLAYER = 0x14
local ADS_START = 0.05
local RELIEF_LAYER = "dual_scope_relief"
local LENS_Z, LENS_RADIUS = 0.50, 4.34 -- make_assets.py, build_lens_mesh
local WAV_TOGGLE = "assets/scope_toggle.wav"
local WAV_ZOOM = "assets/scope_zoom.wav"
local WAV_MODE = "assets/scope_mode.wav"
local ZOOM_TIERS = { 2, 4, 6, 8, 12 }
local VISION_MODES = {
    { id = "off", label = "Optical", color = {r=1, g=0.84, b=0.49, a=0.96} },
    { id = "nvg", label = "Night Vision", color = {r=0.68, g=1, b=0.72, a=0.96} },
    { id = "amber", label = "Amber", color = {r=1, g=0.88, b=0.55, a=0.96} },
    { id = "thermal", label = "Thermal-Edge", color = {r=1, g=0.95, b=0.84, a=0.96} },
}

local RETICLE_STYLES = {
    { id = "mil-dot", label = "Mil-Dot Tactical" },
    { id = "duplex", label = "Heavy Duplex" },
    { id = "crosshair", label = "Fine Crosshair" },
    { id = "rangefinder", label = "Stadia Rangefinder" },
}

-- The initial pass is identity even if camera assignment fails. Only the bound
-- pass receives a nonzero crop and tint. Thermal-Edge is false color from light
-- and contrast. RTT views need no depth prepass or actor information.
local LENS_WGSL = [[
fn lens_luma(c: vec3f) -> f32 {
    return max(dot(c, vec3f(0.2126, 0.7152, 0.0722)), 0.0);
}

fn mod_post(uv: vec2f, scene: vec4f, u: ModPostUniforms) -> vec4f {
    let p = u.params[0];
    if p.z <= 0.0 {
        return scene;
    }
    let delta = uv - vec2f(0.5);
    let st = vec2f(0.5) + delta * p.z;
    let src = textureSampleLevel(scene_tex, scene_sampler, st, 0.0);
    let lum = lens_luma(src.rgb);
    var rgb = src.rgb;
    if p.x > 2.5 {
        let step_uv = 1.0 / max(u.resolution, vec2f(1.0));
        let dx = vec2f(step_uv.x, 0.0);
        let dy = vec2f(0.0, step_uv.y);
        let a = lens_luma(textureSampleLevel(scene_tex, scene_sampler, st + dx, 0.0).rgb);
        let b = lens_luma(textureSampleLevel(scene_tex, scene_sampler, st - dx, 0.0).rgb);
        let c = lens_luma(textureSampleLevel(scene_tex, scene_sampler, st + dy, 0.0).rgb);
        let d = lens_luma(textureSampleLevel(scene_tex, scene_sampler, st - dy, 0.0).rgb);
        let edge = smoothstep(0.025, 0.28, length(vec2f(a - b, c - d)));
        let heat = clamp(sqrt(lum) * 0.82 + edge * 0.56, 0.0, 1.0);
        let base = mix(vec3f(0.016,0.022,0.08), vec3f(0.58,0.065,0.12), smoothstep(0.08,0.65,heat));
        let hot = mix(vec3f(1.0,0.38,0.04), vec3f(1.0,0.98,0.87), smoothstep(0.78,1.0,heat));
        rgb = mix(base, hot, smoothstep(0.45,0.84,heat));
    } else if p.x > 1.5 {
        rgb = vec3f(1.0,0.59,0.16) * (0.025 + pow(lum, 0.78) * 1.19);
    } else if p.x > 0.5 {
        let gain = 1.0 - exp(-3.25 * sqrt(lum));
        let scan = 0.98 + 0.02 * sin(uv.y * u.resolution.y * 2.4 + u.time * 1.5);
        rgb = vec3f(0.16,1.0,0.39) * (0.024 + gain * scan);
    }
    let rim = smoothstep(0.35, 0.50, length(delta));
    return vec4f(mix(src.rgb, rgb, p.y) * (1.0 - rim * p.w), src.a);
}
]]

type Vec3 = { x: number, y: number, z: number }
type Quat = { x: number, y: number, z: number, w: number }
type Pose = { pos: Vec3, forward: Vec3, right: Vec3, up: Vec3 }
type View = {
    eye: Vec3, forward: Vec3, right: Vec3, up: Vec3, fov_deg: number,
    is_aiming: boolean, aim_blend: number, weapon_drawn: boolean,
    weapon_form: number?, weapon_editor_id: string?, has_scope: boolean,
    scope_fov_deg: number?, sighting_node: Pose?, crosshair_dist: number?,
}
type Frame = {
    mesh: {translation: Vec3, rotation: Quat, scale: number},
    camera: Vec3, lens: Vec3, right: Vec3, up: Vec3,
    fov: number, crop: number, rim: number, blend: number,
}

local clamp = math.clamp
local manual_latched, ads_enabled, scope_active = false, true, false
local zoom_idx, mode_idx, magnification = 2, 1, 4.0
local scope_diameter, shader_intensity = 0.42, 0.88
local reticle_id = "mil-dot"
local rtt_resolution, rtt_update_hz = 512, 60.0
local config_panel: any = nil
local config_open = false
local fn_toggle, fn_zoom, fn_mode, fn_config, fn_demo = 0, 0, 0, 0, 0
local demo_time: number? = nil
local demo_stage = 0
local retry_in, manual_blend = 0.0, 0.0
local relief_weight: number? = nil
local last_form: number? = nil
local last_editor_id: string? = nil
local camera_handle: any = nil
local mesh_handle: any = nil
local shader_handle: any = nil
local last_frame: Frame? = nil
local last_mode, last_strength, last_crop, last_rim = 0, 0, 0, 0

local function play_cue(asset: string, vol: number, pitch: number)
    audio.play_sound_2d(asset, vol, pitch)
end

local function offset(a: Vec3, b: Vec3, s: number): Vec3
    return { x = a.x + b.x*s, y = a.y + b.y*s, z = a.z + b.z*s }
end

local function dot(a: Vec3, b: Vec3): number
    return a.x*b.x + a.y*b.y + a.z*b.z
end

-- Convert Game-space orthonormal basis (fwd=+Y, right=+X, up=+Z) into a unit Game quaternion.
local function basis_to_game_quat(right: Vec3, fwd: Vec3, up: Vec3): Quat
    local m00, m01, m02 = right.x, fwd.x, up.x
    local m10, m11, m12 = right.y, fwd.y, up.y
    local m20, m21, m22 = right.z, fwd.z, up.z

    local trace = m00 + m11 + m22
    local qx: number, qy: number, qz: number, qw: number
    if trace > 0.0 then
        local s = math.sqrt(trace + 1.0) * 2.0
        qw = 0.25 * s
        qx = (m21 - m12) / s
        qy = (m02 - m20) / s
        qz = (m10 - m01) / s
    elseif m00 > m11 and m00 > m22 then
        local s = math.sqrt(1.0 + m00 - m11 - m22) * 2.0
        qw = (m21 - m12) / s
        qx = 0.25 * s
        qy = (m01 + m10) / s
        qz = (m02 + m20) / s
    elseif m11 > m22 then
        local s = math.sqrt(1.0 + m11 - m00 - m22) * 2.0
        qw = (m02 - m20) / s
        qx = (m01 + m10) / s
        qy = 0.25 * s
        qz = (m12 + m21) / s
    else
        local s = math.sqrt(1.0 + m22 - m00 - m11) * 2.0
        qw = (m10 - m01) / s
        qx = (m02 + m20) / s
        qy = (m12 + m21) / s
        qz = 0.25 * s
    end

    local qlen = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
    if qlen < 1e-6 then
        return {x=0, y=0, z=0, w=1}
    end
    return { x = qx / qlen, y = qy / qlen, z = qz / qlen, w = qw / qlen }
end

local function read_config()
    local sa = config.get_bool("start_active")
    if sa ~= nil then
        manual_latched = sa
    end
    local ads = config.get_bool("ads_scope")
    if ads ~= nil then
        ads_enabled = ads
    end
    local zt = config.get_int("default_zoom_tier")
    if zt ~= nil then
        zoom_idx = math.floor(clamp(zt, 1, #ZOOM_TIERS))
        magnification = ZOOM_TIERS[zoom_idx]
    end
    local vm = config.get_int("default_vision_mode")
    if vm ~= nil then
        mode_idx = math.floor(clamp(vm, 1, #VISION_MODES))
    end
    local sd = config.get_float("scope_diameter")
    if sd ~= nil then
        scope_diameter = clamp(sd, 0.30, 0.56)
    end
    local rs = config.get_text("reticle_style")
    if rs ~= nil then
        for _, r in ipairs(RETICLE_STYLES) do
            if r.id == rs then
                reticle_id = rs
                break
            end
        end
    end
    local res = config.get_int("rtt_resolution")
    if res ~= nil then
        rtt_resolution = math.floor(clamp(res, 128, 512))
    end
    local hz = config.get_float("rtt_update_hz")
    if hz ~= nil then
        rtt_update_hz = clamp(hz, 15.0, 60.0)
    end
    local si = config.get_float("shader_intensity")
    if si ~= nil then
        shader_intensity = clamp(si, 0.0, 1.0)
    end
end

-- [design] The host aligns the sights, then eases this camera-local target
-- over 40 ms. Lift during the raise and settle back onto the eye line at
-- full ADS. The near-plane allowance moves the whole rig with the lens.
-- Zero eases out while lowering. Nil removes the layer entirely.
local function set_relief(weight: number?): boolean
    if weight == relief_weight then return true end
    if weight == nil then
        local removed, err = input_camera.clear_viewmodel_offset_layer(RELIEF_LAYER)
        if removed == nil then
            log.warn("dual-render-scope: clear relief failed: " .. tostring(err and err.message))
            return false
        end
        relief_weight = nil
        return true
    end
    local ok, err = input_camera.set_viewmodel_offset_layer(RELIEF_LAYER, {
        offset = { x = 0, y = -8.35, z = 2 * (1 - weight) },
        blend = weight,
    })
    if not ok then
        log.warn("dual-render-scope: set relief failed: " .. tostring(err and err.message))
        return false
    end
    relief_weight = weight
    return true
end

local function make_frame(v: View, dt: number, ads: number): Frame
    manual_blend = if manual_latched then math.min(1, manual_blend + dt * 6) else 0
    local blend = math.max(ads, manual_blend)
    local node = if ads > 0 then v.sighting_node else nil
    local f, r, u = v.forward, v.right, v.up
    local mount = offset(v.eye, f, 18)
    -- The published node already includes the applied layer. Follow it even
    -- during partial ADS and swaps, without reapplying the target or easing.
    if node and dot(node.forward, f) > 0 and dot(node.up, u) > 0
        and dot(offset(node.pos, v.eye, -1), f) > 0 then
        mount, f, r, u = node.pos, node.forward, node.right, node.up
    end

    local depth = dot(offset(mount, v.eye, -1), v.forward)
    local tan_half = math.tan(math.rad(clamp(v.fov_deg, 1, 150)) * 0.5)
    local diameter = scope_diameter * (0.78 + 0.22 * blend)
    local scale = depth * diameter * tan_half / (LENS_RADIUS + LENS_Z * diameter * tan_half)
    local lens = offset(mount, f, -LENS_Z * scale)
    local rot = basis_to_game_quat(r, f, u)

    -- Match the *displayed* size of a distant object relative to the main
    -- view. The disc only covers a fraction of the viewport. Use the full
    -- native RTT down to 15 degrees, then sample a centered subregion.
    if not scope_active or v.weapon_form ~= last_form or v.weapon_editor_id ~= last_editor_id then
        local sight = v.scope_fov_deg
        magnification = if v.has_scope and sight and sight > 0 and sight < 120
            then clamp(tan_half / math.tan(math.rad(sight) * 0.5), 1, ZOOM_TIERS[zoom_idx])
            else ZOOM_TIERS[zoom_idx]
        last_form, last_editor_id = v.weapon_form, v.weapon_editor_id
    end
    local goal = ZOOM_TIERS[zoom_idx]
    magnification += (goal - magnification) * (1 - math.exp(-16 * dt))
    if math.abs(magnification - goal) < 0.002 then magnification = goal end
    local desired = diameter * tan_half / magnification
    local fov = clamp(math.deg(2 * math.atan(desired)), 15, 120)
    return {
        mesh = { translation = mount, rotation = rot, scale = scale },
        camera = offset(mount, f, 4.5 * scale + 1),
        lens = lens, right = r, up = u, blend = blend,
        fov = fov, crop = math.min(1, desired / math.tan(math.rad(fov) * 0.5)),
        rim = 0.17 + (1 - blend) * (if v.is_aiming then 0.33 else 0.46),
    }
end

-- Single allocation per owner generation. A normal stow only disables these.
local function destroy_pipeline()
    if shader_handle then render_fx.remove_post_shader(shader_handle) end
    if camera_handle then render_fx.destroy_render_camera(camera_handle) end
    if mesh_handle then mod_scope.release_handle(mesh_handle) end
    shader_handle, camera_handle, mesh_handle, last_frame = nil, nil, nil, nil
    last_mode = 0
end

local function failed(op: string, err: any): boolean
    log.warn("dual-render-scope: " .. op .. " failed: " .. tostring(err and err.message))
    return false
end

local function update_pipeline(frame: Frame): boolean
    local err
    if not camera_handle then
        camera_handle, err = render_fx.create_render_camera({
            camera_key = "b42_scope_rtt", pos = frame.camera, rot = frame.mesh.rotation,
            fov_deg = frame.fov, width = rtt_resolution, height = rtt_resolution, update_hz = rtt_update_hz,
        })
        if not camera_handle then return failed("camera", err) end
        mesh_handle, err = vfx.spawn_mesh_instance({
            asset = "assets/b42_scope.glb", transform = frame.mesh, visible = true,
        })
        if not mesh_handle then return failed("mesh", err) end
        local bound, bind_err = render_fx.bind_render_camera_to_mesh(camera_handle, mesh_handle, "viewmodel:ScopeLens")
        if not bound then return failed("lens binding", bind_err) end

        shader_handle, err = render_fx.register_post_shader({
            shader_key = "b42_lens", priority = 12, wgsl_source = LENS_WGSL,
            params = {0, 0, 0, 0},
        })
        if not shader_handle then return failed("lens shader", err) end
        local routed, route_err = render_fx.set_camera_post_shader(camera_handle, shader_handle)
        if not routed then return failed("shader routing", route_err) end
    else
        local moved, move_err = vfx.update_mesh_instance(mesh_handle, frame.mesh, true)
        if not moved then return failed("mesh update", move_err) end
        local ok, cam_err = render_fx.update_render_camera(camera_handle, frame.camera, frame.mesh.rotation, frame.fov, true)
        if not ok then return failed("camera update", cam_err) end
    end
    if last_mode ~= mode_idx or last_strength ~= shader_intensity
        or math.abs(frame.crop - last_crop) > 0.00001 or math.abs(frame.rim - last_rim) > 0.0001 then
        local ok, shader_err = render_fx.update_post_shader_uniforms(shader_handle,
            {mode_idx - 1, shader_intensity, frame.crop, frame.rim}, true)
        if not ok then return failed("lens uniforms", shader_err) end
        last_mode, last_strength, last_crop, last_rim = mode_idx, shader_intensity, frame.crop, frame.rim
    end
    last_frame = frame
    return true
end

local function set_controls(active: boolean): boolean
    local scope = render_fx.set_suppress_vanilla_scope(active)
    local cross = hud_overlay.set_vanilla_hud_hidden("crosshair", active)
    local wheel_in = input.set_bind_consumed("dual_scope_in", active)
    local wheel_out = input.set_bind_consumed("dual_scope_out", active)
    local key = input.set_bind_consumed("dual_scope_zoom", active)
    return scope and cross and wheel_in and wheel_out and key or false
end

-- Strokes have no update API. Retain the group until its projected pose or
-- styling changes, release before replacing it, and update the text in place.
local strokes: {any} = {}
local label: any = nil
local last_text = ""
local previous: {number}? = nil
local previous_style, previous_mode = "", 0
local ink = {r=0.012, g=0.009, b=0.006, a=0.97}

local function clear_strokes()
    for _, handle in ipairs(strokes) do mod_scope.release_handle(handle) end
    table.clear(strokes)
    previous = nil
end

local function clear_reticle()
    clear_strokes()
    if label then mod_scope.release_handle(label) end
    label, last_text = nil, ""
end

local function keep(handle: any)
    if handle then table.insert(strokes, handle) end
end

local function project_reticle(frame: Frame, distance: number?)
    if frame.blend < 0.53 then
        clear_reticle()
        return
    end
    local radius = LENS_RADIUS * frame.mesh.scale
    local c = hud_overlay.world_to_screen(frame.lens)
    local right = hud_overlay.world_to_screen(offset(frame.lens, frame.right, radius))
    local up = hud_overlay.world_to_screen(offset(frame.lens, frame.up, radius))
    if not c or not c.on_screen or not right or not up or right.depth <= 0 or up.depth <= 0 then
        clear_reticle()
        return
    end
    local x, y = c.x, c.y
    local rx, ry = right.x - x, right.y - y
    local ux, uy = up.x - x, up.y - y
    local coords = { x, y, rx, ry, ux, uy }
    local changed = not previous or previous_style ~= reticle_id or previous_mode ~= mode_idx
    if previous and not changed then
        for i, value in ipairs(coords) do
            if math.abs(value - previous[i]) > 0.00018 then
                changed = true
                break
            end
        end
    end
    local accent = VISION_MODES[mode_idx].color
    if changed then
        clear_strokes()
        local function line(a: number, b: number, d: number, e: number, w: number)
            local x1, y1 = x + rx*a + ux*b, y + ry*a + uy*b
            local x2, y2 = x + rx*d + ux*e, y + ry*d + uy*e
            if math.min(x1,y1,x2,y2) < 0 or math.max(x1,y1,x2,y2) > 1 then return end
            keep(hud_overlay.draw_line({
                x=x1, y=y1, x2=x2, y2=y2, width=w, color=ink, z_order=40,
            }))
        end
        local function dot_at(a: number, b: number, center: boolean)
            local px, py = x + rx*a + ux*b, y + ry*a + uy*b
            if px < 0 or py < 0 or px > 1 or py > 1 then return end
            keep(hud_overlay.draw_circle({
                x=px, y=py, radius=if center then 2.25 else 1.75, width=2,
                color=if center then accent else ink, z_order=41,
            }))
        end
        local heavy = if reticle_id == "duplex" then 4.5 elseif reticle_id == "crosshair" then 1 else 3
        for _, sign in ipairs({-1, 1}) do
            line(0.034*sign, 0, 0.46*sign, 0, 1.15)
            line(0, 0.034*sign, 0, 0.46*sign, 1.15)
            line(0.46*sign, 0, 0.94*sign, 0, heavy)
            line(0, 0.46*sign, 0, if sign < 0 then -0.67 else 0.94, heavy)
            if reticle_id == "mil-dot" then
                for i = 1, 4 do
                    dot_at(0.093*i*sign, 0, false)
                    dot_at(0, 0.093*i*sign, false)
                end
            elseif reticle_id == "rangefinder" then
                for i = 1, 5 do
                    line(0, -i*0.084, sign*(0.03 + i*0.014), -i*0.084, 1)
                end
            end
        end
        dot_at(0, 0, true)
        previous, previous_style, previous_mode = coords, reticle_id, mode_idx
    end

    local metres = if distance and distance > 0 then string.format("%.0fm", distance / 70) else "--m"
    local text = string.format("%.1fx | %s", magnification, metres)
    if changed or text ~= last_text or not label then
        -- Text is left-anchored in this host even with centered line alignment.
        local spec = {
            x=clamp(x - ux*0.76 - math.abs(rx)*0.016*#text, 0, 1),
            y=clamp(y - uy*0.76, 0, 1),
            text=text, font_size=12, color=accent, align="center", shadow=true, z_order=42,
        }
        if label then
            hud_overlay.update_text(label, spec)
        else
            label = hud_overlay.draw_text(spec)
        end
        last_text = text
    end
end

local function stow()
    set_relief(nil)
    manual_blend = 0
    if not scope_active then return end
    scope_active = false
    set_controls(false)
    clear_reticle()
    local frame = last_frame
    if frame then
        local mesh_ok = vfx.update_mesh_instance(mesh_handle, frame.mesh, false)
        local cam_ok = render_fx.update_render_camera(camera_handle, frame.camera, frame.mesh.rotation, frame.fov, false)
        local pass_ok = render_fx.update_post_shader_uniforms(shader_handle, {0, 0, 0, 0}, false)
        last_mode = 0
        if not (mesh_ok and cam_ok and pass_ok) then destroy_pipeline() end
    end
end

local function sync_config_panel_values()
    if not config_panel or not config_open then return end
    local function set(id: string, kind: string, value: any)
        ui_menus.set_widget_value(config_panel, id, {kind=kind, value=value})
    end
    set("scope_toggle", "toggle", manual_latched)
    set("ads_toggle", "toggle", ads_enabled)
    set("zoom_slider", "slider", zoom_idx)
    set("mode_list", "list-selection", VISION_MODES[mode_idx].id)
    set("reticle_list", "list-selection", reticle_id)
    set("diameter_slider", "slider", math.round(scope_diameter * 100))
    set("shader_slider", "slider", math.round(shader_intensity * 100))
    set("status_readout", "text", string.format("%s  |  %.1fx  |  %s  |  %s",
        if scope_active then "DEPLOYED" else "STOWED", ZOOM_TIERS[zoom_idx], VISION_MODES[mode_idx].label, reticle_id))
end

local function build_config_panel()
    if config_panel ~= nil then
        ui_menus.destroy_panel(config_panel)
        config_panel = nil
    end

    local p, err = ui_menus.create_panel({
        panel_key = "dual_scope_config",
        title = "B42 3D DUAL-RENDER OPTICS  //  SETTINGS",
        x = 0.16,
        y = 0.14,
        w = 0.68,
        h = 0.72,
        modal = true,
        layout = "grid",
        grid_columns = 2,
        bg_color = { r = 0.04, g = 0.04, b = 0.05, a = 0.94 },
        border_color = { r = 0.88, g = 0.72, b = 0.36, a = 0.95 },
        accent_color = { r = 0.96, g = 0.80, b = 0.42, a = 1.0 },
        visible = false,
    })
    if not p then
        log.error("dual-render-scope: create_panel failed: " .. tostring(err and err.message))
        return
    end
    config_panel = p

    ui_menus.upsert_widget(p, {
        widget_id = "main_tabs",
        kind = "tabs",
        order = 0,
        grid_span = 2,
        labels = { "Optic & ADS", "Tint & Reticle", "3D Tube" },
        active_index = 0,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "status_readout",
        kind = "label",
        order = 1,
        grid_span = 2,
        text = "SCOPE: STOWED  |  ZOOM: 4.0x  |  TINT: OPTICAL",
        font_size = 13.0,
        color = { r = 0.96, g = 0.86, b = 0.58, a = 1.0 },
        align = "left",
    })

    -- TAB 0: Optic & ADS
    ui_menus.upsert_widget(p, {
        widget_id = "ads_toggle",
        kind = "toggle",
        parent_tab = 0,
        order = 10,
        grid_span = 1,
        label = "Automatic Scoped ADS",
        checked = ads_enabled,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "scope_toggle",
        kind = "toggle",
        parent_tab = 0,
        order = 11,
        grid_span = 1,
        label = "Latch Scope Active [B]",
        checked = manual_latched,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "zoom_slider",
        kind = "slider",
        parent_tab = 0,
        order = 20,
        grid_span = 2,
        label = "Zoom step  /  2x  4x  6x  8x  12x",
        min = 1,
        max = #ZOOM_TIERS,
        step = 1,
        value = zoom_idx,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "zoom_btn",
        kind = "button",
        parent_tab = 0,
        order = 30,
        grid_span = 1,
        label = "Cycle Magnification [Z]",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "close_btn",
        kind = "button",
        parent_tab = 0,
        order = 31,
        grid_span = 1,
        label = "Close Settings [F9 / ESC]",
        enabled = true,
        accent = false,
    })

    -- TAB 1: Tint & Reticle
    ui_menus.upsert_widget(p, {
        widget_id = "mode_list",
        kind = "scroll-list",
        parent_tab = 1,
        order = 10,
        grid_span = 1,
        max_height_px = 210.0,
        selected_id = VISION_MODES[mode_idx].id,
        items = {
            { id = "off", label = "Off (Optical)", sublabel = "Natural color through the lens", badge = "OPT" },
            { id = "nvg", label = "Night Vision", sublabel = "Green low-light amplification", badge = "NVG" },
            { id = "amber", label = "Amber Optic", sublabel = "Optional Mojave amber rangefinder tint", badge = "AMB" },
            { id = "thermal", label = "Thermal-Edge", sublabel = "False color with contrast outlines", badge = "EDG" },
        },
    })

    ui_menus.upsert_widget(p, {
        widget_id = "reticle_list",
        kind = "scroll-list",
        parent_tab = 1,
        order = 11,
        grid_span = 1,
        max_height_px = 210.0,
        selected_id = reticle_id,
        items = {
            { id = "mil-dot", label = "Mil-Dot Tactical", sublabel = "B42 duplex posts with mil-dot stadia ticks", badge = "MIL" },
            { id = "duplex", label = "Heavy Duplex", sublabel = "Clean traditional hunting/sniper duplex cross", badge = "DUP" },
            { id = "crosshair", label = "Fine Crosshair", sublabel = "Tight gap precision crosshair with center dot", badge = "XHR" },
            { id = "rangefinder", label = "Stadia Rangefinder", sublabel = "Extended stadia hash scale", badge = "RNG" },
        },
    })

    ui_menus.upsert_widget(p, {
        widget_id = "shader_slider",
        kind = "slider",
        parent_tab = 1,
        order = 20,
        grid_span = 1,
        label = "Optional Tint Strength (%)",
        min = 0,
        max = 100,
        step = 5,
        value = math.floor(shader_intensity * 100.0 + 0.5),
    })

    ui_menus.upsert_widget(p, {
        widget_id = "mode_btn",
        kind = "button",
        parent_tab = 1,
        order = 21,
        grid_span = 1,
        label = "Cycle Optic Tint [N]",
        enabled = true,
        accent = true,
    })

    -- TAB 2: 3D Tube
    ui_menus.upsert_widget(p, {
        widget_id = "diameter_slider",
        kind = "slider",
        parent_tab = 2,
        order = 10,
        grid_span = 2,
        label = "3D Scope Aperture Diameter (% of Screen Height)",
        min = 30,
        max = 56,
        step = 2,
        value = math.floor(scope_diameter * 100.0 + 0.5),
    })

    ui_menus.upsert_widget(p, {
        widget_id = "reset_btn",
        kind = "button",
        parent_tab = 2,
        order = 20,
        grid_span = 2,
        label = "Reset B42 Scope Defaults",
        enabled = true,
        accent = false,
    })

    sync_config_panel_values()
end

local function set_config_open(open: boolean)
    if open and not config_panel then build_config_panel() end
    if config_panel and ui_menus.set_panel_visible(config_panel, open) then
        config_open = open
        sync_config_panel_values()
    end
end

local function set_zoom(index: number)
    if index == zoom_idx then return end
    zoom_idx = index
    play_cue(WAV_ZOOM, 0.68, 0.94 + (index - 1) * 0.06)
    sync_config_panel_values()
end

local function set_mode(index: number)
    if index == mode_idx then return end
    mode_idx = index
    play_cue(WAV_MODE, 0.64, 0.96 + (index - 1) * 0.04)
    sync_config_panel_values()
end

local function toggle_scope()
    demo_time = nil
    manual_latched = not manual_latched
    sync_config_panel_values()
end

function on_init()
    read_config()
    input.register_action("dual_scope_toggle", "KeyB")
    input.register_action("dual_scope_zoom", "KeyZ")
    input.register_action("dual_scope_in", "MouseWheelUp")
    input.register_action("dual_scope_out", "MouseWheelDown")
    input.register_action("dual_scope_mode", "KeyN")
    input.register_action("dual_scope_config", "F9")
    events.subscribe("tick")
    events_v02.subscribe("input-action")
    events_v02.subscribe("weapon-fire")
    events_v03.subscribe("ui-menu")

    fn_toggle = script.register_function("DualScope_Toggle", {}, "text")
    fn_zoom = script.register_function("DualScope_Zoom", {}, "text")
    fn_mode = script.register_function("DualScope_Mode", {}, "text")
    fn_config = script.register_function("DualScope_Config", {}, "text")
    fn_demo = script.register_function("DualScope_Demo", {}, "text")
end

function on_call(id: number, _args: {any}, _ctx: any)
    if id == fn_toggle then
        toggle_scope()
        return if manual_latched then "latched" else "automatic"
    elseif id == fn_config then
        set_config_open(not config_open)
        return if config_open then "open" else "closed"
    elseif id == fn_zoom then
        demo_time = nil
        set_zoom(zoom_idx % #ZOOM_TIERS + 1)
        return string.format("%.1fx", ZOOM_TIERS[zoom_idx])
    elseif id == fn_mode then
        demo_time = nil
        set_mode(mode_idx % #VISION_MODES + 1)
        return VISION_MODES[mode_idx].label
    elseif id == fn_demo then
        demo_time, demo_stage, manual_latched = 0, 0, true
        set_zoom(1)
        set_mode(1)
        return "started"
    end
    return nil
end

function on_event_v02(kind: string, data: any)
    if kind == "weapon-fire" then
        if scope_active and data.shooter == PLAYER then
            input_camera.add_camera_trauma(0.075, 0.095)
        end
        return
    end
    if kind ~= "input-action" or not data.pressed then return end
    local action = data.name
    if action == "dual_scope_config" then
        set_config_open(not config_open)
    elseif action == "dual_scope_toggle" then
        toggle_scope()
    elseif scope_active and not config_open then
        demo_time = nil
        if action == "dual_scope_in" then
            set_zoom(math.min(#ZOOM_TIERS, zoom_idx + 1))
        elseif action == "dual_scope_out" then
            set_zoom(math.max(1, zoom_idx - 1))
        elseif action == "dual_scope_zoom" then
            set_zoom(zoom_idx % #ZOOM_TIERS + 1)
        elseif action == "dual_scope_mode" then
            set_mode(mode_idx % #VISION_MODES + 1)
        end
    end
end

function on_event_v03(ev: any)
    if ev.kind ~= "ui-menu" or ev.panel_key ~= "dual_scope_config" or not config_panel then return end
    local id, kind = ev.widget_id, ev.event_kind
    demo_time = nil
    if kind == "panel-closed" then
        config_open = false
    elseif kind == "toggle-changed" then
        if id == "scope_toggle" then manual_latched = ev.int_value ~= 0 end
        if id == "ads_toggle" then ads_enabled = ev.int_value ~= 0 end
    elseif kind == "slider-changed" then
        if id == "zoom_slider" then set_zoom(clamp(math.round(ev.float_value), 1, #ZOOM_TIERS)) end
        if id == "diameter_slider" then scope_diameter = clamp(ev.float_value / 100, 0.30, 0.56) end
        if id == "shader_slider" then shader_intensity = clamp(ev.float_value / 100, 0, 1) end
    elseif kind == "list-selected" then
        if id == "mode_list" then
            for i, mode in ipairs(VISION_MODES) do
                if mode.id == ev.text_value then set_mode(i) end
            end
        elseif id == "reticle_list" then
            reticle_id = ev.text_value
        end
    elseif kind == "clicked" then
        if id == "zoom_btn" then set_zoom(zoom_idx % #ZOOM_TIERS + 1) end
        if id == "mode_btn" then set_mode(mode_idx % #VISION_MODES + 1) end
        if id == "close_btn" then set_config_open(false) end
        if id == "reset_btn" then
            ads_enabled, manual_latched = true, false
            zoom_idx, mode_idx, scope_diameter, shader_intensity, reticle_id = 2, 1, 0.42, 0.88, "mil-dot"
        end
    end
    sync_config_panel_values()
end

local function step_demo(dt: number)
    if not demo_time then return end
    demo_time += dt
    local stage = math.floor(demo_time / 1.5)
    if stage == demo_stage then return end
    demo_stage = stage
    if stage >= 5 then
        demo_time = nil
        set_zoom(2)
        set_mode(1)
    else
        set_zoom(stage + 1)
        set_mode(stage)
    end
end

function on_event(kind: string, data: any)
    if kind ~= "tick" then return end
    local view = input_camera.player_view()
    local dt = clamp(data.dt, 0, 0.1)
    retry_in = math.max(0, retry_in - dt)
    step_demo(dt)
    local was_active = scope_active
    local ads = if view and view.weapon_drawn
        then clamp((view.aim_blend - ADS_START) / (1 - ADS_START), 0, 1) else 0
    local scoped = view and view.has_scope and ads > 0
    if not view or not (manual_latched or (ads_enabled and scoped)) then
        stow()
    elseif retry_in <= 0 then
        local frame = make_frame(view, dt, ads)
        local weight = if not scoped then nil elseif view.is_aiming == false then 0 else ads
        if not update_pipeline(frame) or (not scope_active and not set_controls(true))
            or not set_relief(weight) then
            -- Restore every override even if only part of activation succeeded.
            set_relief(nil)
            set_controls(false)
            scope_active = false
            clear_reticle()
            destroy_pipeline()
            retry_in = 2
        else
            scope_active = true
            project_reticle(frame, view.crosshair_dist)
        end
    end
    if was_active ~= scope_active then
        play_cue(WAV_TOGGLE, 0.56, if scope_active then 1.06 else 0.88)
        sync_config_panel_values()
    end
end

function on_config_changed(_key: string)
    local resolution, hz = rtt_resolution, rtt_update_hz
    read_config()
    -- These two properties are immutable on an existing camera.
    if resolution ~= rtt_resolution or hz ~= rtt_update_hz then
        stow()
        destroy_pipeline()
    elseif not ads_enabled and not manual_latched then
        stow()
    end
    sync_config_panel_values()
end

-- The host rejects render-ext mutations in on_shutdown. Owner retirement
-- removes RELIEF_LAYER, HUD suppression, consumed binds and the RTT binding.
