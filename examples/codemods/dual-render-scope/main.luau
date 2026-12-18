--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Dual-render 3D optic for Code Mods 0.5: binds directly to the weapon's real
-- engine optic mount via `scene` with no proxy GLB or hardcoded weapon offsets,
-- using native 1..=120 degree variable RTT camera FOV and 1024x1024 default RTT.
local PLAYER = 0x14
local ADS_START = 0.05
local WAV_TOGGLE = "assets/scope_toggle.wav"
local WAV_ZOOM = "assets/scope_zoom.wav"
local WAV_MODE = "assets/scope_mode.wav"
local ZOOM_TIERS = { 2, 4, 6, 8, 12 }
local VISION_MODES = {
    { id = "off", label = "Optical", color = { r = 1, g = 0.84, b = 0.49, a = 0.96 } },
    { id = "nvg", label = "Night Vision", color = { r = 0.68, g = 1, b = 0.72, a = 0.96 } },
    { id = "amber", label = "Amber", color = { r = 1, g = 0.88, b = 0.55, a = 0.96 } },
    { id = "thermal", label = "Thermal", color = { r = 1, g = 0.95, b = 0.84, a = 0.96 } },
}

local RETICLE_STYLES = {
    { id = "mil-dot", label = "Mil-Dot Tactical" },
    { id = "duplex", label = "Heavy Duplex" },
    { id = "crosshair", label = "Fine Crosshair" },
    { id = "rangefinder", label = "Stadia Rangefinder" },
}

-- [design] A shader that reads mod_heat is skipped on cameras without a heat mask.
-- Share the optical/reticle pass and bind two mutually exclusive passes.
-- `p.z > 0.0` gates activation; native 1-degree min camera FOV handles zoom without digital cropping.
local OPTICAL = [[
fn vision(st: vec2f, src: vec3f, lum: f32, mode: f32) -> vec3f {
    if mode > 1.5 {
        return vec3f(1.0,0.59,0.16) * (0.025 + pow(lum, 0.78) * 1.19);
    }
    if mode > 0.5 {
        return vec3f(0.22,1.0,0.46) * (0.018 + 1.0 - exp(-1.45 * pow(lum, 0.76)));
    }
    return src;
}
]]
local THERMAL = [[
fn vision(st: vec2f, src: vec3f, lum: f32, mode: f32) -> vec3f {
    let heat = mod_heat(st);
    let cold = mix(vec3f(0.012,0.018,0.042), vec3f(0.32,0.40,0.53), sqrt(saturate(lum)));
    let hot = mix(vec3f(1.0,0.30,0.035), vec3f(1.0,0.98,0.80), smoothstep(0.6,1.0,heat));
    return mix(cold, hot, smoothstep(0.0,0.55,heat));
}
]]
local LENS = [[
fn mod_post(uv: vec2f, scene: vec4f, u: ModPostUniforms) -> vec4f {
    let p = u.params[0];
    if p.z <= 0.0 { return scene; }
    let delta = uv - vec2f(0.5);
    let src = textureSampleLevel(scene_tex, scene_sampler, uv, 0.0);
    let lum = max(dot(src.rgb, vec3f(0.2126, 0.7152, 0.0722)), 0.0);
    let rim = smoothstep(0.35, 0.50, length(delta));
    let glass = mix(src.rgb, vision(uv, src.rgb, lum, p.x), p.y) * (1.0 - rim * p.w);
    let style = u.params[1].x;
    let q = 2.0 * delta;
    let a = abs(q);
    let t = max(a.x,a.y);
    let h = min(a.x,a.y);
    let px = 2.0 / u.resolution.x;
    let fine = max(0.003, 0.45 * px);
    let post = select(select(0.011,0.016,style == 2.0), fine, style == 3.0);
    let stop = select(0.94,0.62,q.y > a.x);
    var dist = max(h - select(fine,post,t > 0.46),max(0.032-t,t-stop));
    if style == 1.0 {
        let tick = clamp(round(t/0.093),1.0,4.0);
        dist = min(dist,length(vec2f(t-0.093*tick,h))-0.012);
    }
    if style == 4.0 {
        let tick = clamp(round(q.y/0.084),1.0,5.0);
        dist = min(dist,max(abs(q.y-tick*0.084)-fine,a.x-0.03-tick*0.014));
    }
    let lens_luminance = dot(glass, vec3f(0.2126,0.7152,0.0722));
    let ink = mix(vec3f(0.33,0.25,0.12),vec3f(0.006),smoothstep(0.015,0.09,lens_luminance));
    let etched = mix(glass,ink,1.0-smoothstep(-0.5*px,0.5*px,dist));
    let dot_color = select(vec3f(1.0,0.70,0.17),vec3f(1.0,0.12,0.035),p.x > 2.5);
    let marked = mix(etched,dot_color,1.0-smoothstep(0.009,0.016,length(q)));
    return vec4f(mix(glass,marked,u.params[1].y),src.a);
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
type SceneModel = {
    id: string, frame: number, reference: number, form: number, asset: string,
    editor_id: string, scoped: boolean, drawn: boolean, aiming: boolean,
    optic: string?, sight: string?, radius: number, mods: number,
}
type SceneNode = {
    id: string, parent: string?, name: string, mesh: boolean,
    world: Pose, camera: Pose, extent: any,
}

local clamp = math.clamp
local ads_enabled, scope_active = true, false
local zoom_idx, mode_idx, magnification = 2, 1, 4.0
local shader_intensity = 0.88
local reticle_id = "mil-dot"
local rtt_resolution, rtt_update_hz = 1024, 60.0
local config_panel: any = nil
local config_open = false
local fn_toggle, fn_zoom, fn_mode, fn_config, fn_demo = 0, 0, 0, 0, 0
local demo_time: number? = nil
local demo_stage = 0
local retry_in = 0.0
local last_form: number? = nil
local last_editor_id: string? = nil
local camera_handle: any = nil
local shader_handle: any = nil
local heat_handle: any = nil
local bound_model_id: string? = nil
local bound_optic_id: string? = nil
local suppressed_vanilla = false
local controls_active = false
local was_bound_live = false
local last_style, last_visible = "", false
local last_cam_pos: Vec3? = nil
local last_cam_rot: Quat? = nil
local last_cam_fov = 60.0
local last_mode, last_strength, last_rim = 0, 0, 0

local function play_cue(asset: string, vol: number, pitch: number)
    audio.play_sound_2d(asset, vol, pitch)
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
        return { x = 0, y = 0, z = 0, w = 1 }
    end
    return { x = qx / qlen, y = qy / qlen, z = qz / qlen, w = qw / qlen }
end

local function read_config()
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
        rtt_resolution = math.floor(clamp(res, 128, 2048))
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

local function failed(op: string, err: any): boolean
    local msg = if type(err) == "table" then err.message else err
    log.warn("dual-render-scope: " .. op .. " failed: " .. tostring(msg))
    return false
end

local function set_vanilla_suppressed(suppress: boolean)
    if suppressed_vanilla == suppress then return end
    if render_fx.set_suppress_vanilla_scope(suppress) then
        suppressed_vanilla = suppress
    end
end

local function set_controls(active: boolean): boolean
    if controls_active == active then return true end
    local cross = hud_overlay.set_vanilla_hud_hidden("crosshair", active)
    local wheel_in = input.set_bind_consumed("dual_scope_in", active)
    local wheel_out = input.set_bind_consumed("dual_scope_out", active)
    local key = input.set_bind_consumed("dual_scope_zoom", active)
    local ok = (cross and wheel_in and wheel_out and key) or false
    if ok or not active then
        controls_active = active
    end
    return ok
end

local function unbind_optic()
    if camera_handle and bound_optic_id ~= nil then
        scene.unbind("optic", camera_handle)
    end
    bound_model_id, bound_optic_id, was_bound_live = nil, nil, false
end

local function destroy_pipeline()
    unbind_optic()
    if heat_handle then render_fx.remove_post_shader(heat_handle) end
    heat_handle = nil
    if shader_handle then render_fx.remove_post_shader(shader_handle) end
    if camera_handle then render_fx.destroy_render_camera(camera_handle) end
    shader_handle, camera_handle = nil, nil
    last_cam_pos, last_cam_rot = nil, nil
    last_mode, last_visible = 0, false
end

-- Only the changing range text uses a HUD handle.
local label: any = nil
local last_text, last_x, last_y, label_mode = "", 0, 0, 0

local function clear_reticle()
    if label then mod_scope.release_handle(label) end
    label, last_text = nil, ""
end

local range_timer, range_hit = 0, nil :: number?
local function range_to(view: View, dt: number): number?
    if view.crosshair_dist and view.crosshair_dist > 0 then
        range_timer = 0
        return view.crosshair_dist
    end
    range_timer -= dt
    if range_timer <= 0 then
        local hit = spatial.raycast(view.eye, {
            x = view.eye.x + view.forward.x * 35000,
            y = view.eye.y + view.forward.y * 35000,
            z = view.eye.z + view.forward.z * 35000,
        })
        range_hit = if hit then hit.distance else nil
        range_timer = 0.1
    end
    return range_hit
end

local function project_reticle(optic_node: SceneNode, radius: number, blend: number, distance: number?)
    if blend < 0.53 then clear_reticle() return end
    local drop = math.max(radius, 0.5) * 0.70
    local anchor = {
        x = optic_node.world.pos.x - optic_node.world.up.x * drop,
        y = optic_node.world.pos.y - optic_node.world.up.y * drop,
        z = optic_node.world.pos.z - optic_node.world.up.z * drop,
    }
    local point = hud_overlay.world_to_screen(anchor)
    if not point or not point.on_screen or point.depth <= 0 then clear_reticle() return end
    local metres = if distance and distance > 0 then string.format("%.0fm", distance / 70) else "--m"
    local text = string.format("%.1fx | %s", magnification, metres)
    if label and text == last_text and mode_idx == label_mode and math.abs(point.x - last_x) < 0.0003
        and math.abs(point.y - last_y) < 0.0003 then return end
    local spec = {
        x = point.x, y = point.y, text = text,
        font_size = 12, color = VISION_MODES[mode_idx].color, align = "center", shadow = true, z_order = 42,
    }
    if label then hud_overlay.update_text(label, spec) else label = hud_overlay.draw_text(spec) end
    last_text, last_x, last_y, label_mode = text, point.x, point.y, mode_idx
end

local function stow(keep_binding: boolean)
    range_timer = 0
    set_controls(false)
    clear_reticle()
    was_bound_live = false
    if not keep_binding then
        set_vanilla_suppressed(false)
        -- Without an optic binding the renderer no longer gates this camera.
        -- Release it even when we were already at hip height before a swap.
        scope_active = false
        destroy_pipeline()
        return
    end
    if not scope_active then return end
    scope_active = false
    if camera_handle and last_cam_pos and last_cam_rot then
        local cam_ok = render_fx.update_render_camera(camera_handle, last_cam_pos, last_cam_rot, last_cam_fov, keep_binding)
        local pass = if last_mode == 4 then heat_handle else shader_handle
        local pass_ok = if pass then render_fx.update_post_shader_uniforms(pass, { 0, 0, 0, 0 }, false) else true
        local reset = render_fx.set_camera_vision(camera_handle, false, 0)
        last_mode = 0
        if not (cam_ok and pass_ok and reset) then
            destroy_pipeline()
        end
    end
end

local function ensure_camera_and_shaders(pos: Vec3, rot: Quat, fov: number): boolean
    local err
    if not camera_handle then
        camera_handle, err = render_fx.create_render_camera({
            camera_key = "b42_scope_rtt",
            pos = pos,
            rot = rot,
            fov_deg = fov,
            width = rtt_resolution,
            height = rtt_resolution,
            update_hz = rtt_update_hz,
        })
        if not camera_handle then return failed("camera", err) end
        shader_handle, err = render_fx.register_post_shader({
            shader_key = "b42_lens",
            priority = 12,
            wgsl_source = OPTICAL .. LENS,
            params = { 0, 0, 0, 0 },
        })
        if not shader_handle then return failed("lens shader", err) end
        local routed, route_err = render_fx.set_camera_post_shader(camera_handle, shader_handle)
        if not routed then return failed("shader routing", route_err) end
        local off, why = render_fx.update_post_shader_uniforms(shader_handle, { 0, 0, 0, 0 }, false)
        if not off then return failed("park lens shader", why) end
    end
    return true
end

local function ensure_optic_bound(model: SceneModel, pos: Vec3, rot: Quat, fov: number): boolean
    if not ensure_camera_and_shaders(pos, rot, fov) then
        return false
    end
    local optic_id = model.optic
    if not optic_id then return false end
    if bound_model_id ~= model.id or bound_optic_id ~= optic_id then
        unbind_optic()
        local ok, err = scene.bind("optic", camera_handle, model.id, optic_id, { x = 0, y = 0, z = 0 }, 0)
        if not ok then
            return failed("scene.bind optic", err)
        end
        bound_model_id = model.id
        bound_optic_id = optic_id
    end
    set_vanilla_suppressed(true)
    return true
end

local sync_config_panel_values: () -> ()
local function activate_ads(view: View, model: SceneModel, optic_node: SceneNode, dt: number, ads: number): boolean
    local dx = optic_node.world.pos.x - view.eye.x
    local dy = optic_node.world.pos.y - view.eye.y
    local dz = optic_node.world.pos.z - view.eye.z
    local dist = math.max(math.sqrt(dx * dx + dy * dy + dz * dz), 1.0)
    local tan_half = math.tan(math.rad(clamp(view.fov_deg, 1, 150)) * 0.5)
    local tan_a = if model.radius > 0.001 then model.radius / dist else tan_half * 0.22

    if not scope_active or view.weapon_form ~= last_form or view.weapon_editor_id ~= last_editor_id then
        local sight = view.scope_fov_deg
        magnification = if view.has_scope and sight and sight > 0 and sight < 120
            then clamp(tan_half / math.tan(math.rad(sight) * 0.5), 1, ZOOM_TIERS[zoom_idx])
            else ZOOM_TIERS[zoom_idx]
        last_form, last_editor_id = view.weapon_form, view.weapon_editor_id
    end
    local goal = ZOOM_TIERS[zoom_idx]
    magnification += (goal - magnification) * (1 - math.exp(-16 * dt))
    if math.abs(magnification - goal) < 0.002 then magnification = goal end

    -- Native 1-degree min variable FOV replaces digital cropping.
    local fov = clamp(math.deg(2.0 * math.atan(tan_a / magnification)), 1.0, 120.0)
    local cam_pos = view.eye
    local cam_rot = basis_to_game_quat(view.right, view.forward, view.up)
    if not ensure_optic_bound(model, cam_pos, cam_rot, fov) then
        return false
    end

    local ok, cam_err = render_fx.update_render_camera(camera_handle, cam_pos, cam_rot, fov, true)
    if not ok then return failed("camera update", cam_err) end
    last_cam_pos, last_cam_rot, last_cam_fov = cam_pos, cam_rot, fov

    local live_now = scene.bound("optic", camera_handle)
    if live_now then
        was_bound_live = true
    elseif was_bound_live then
        return failed("optic mount lost", "engine cleared live optic status")
    end

    local thermal = mode_idx == 4
    local err
    if thermal and not heat_handle then
        heat_handle, err = render_fx.register_post_shader({
            shader_key = "b42_thermal",
            priority = 13,
            wgsl_source = THERMAL .. LENS,
            params = { 0, 0, 0, 0 },
        })
        if not heat_handle then
            failed("thermal shader (returning to optical)", err)
            mode_idx, thermal = 1, false
            sync_config_panel_values()
        else
            local routed, why = render_fx.set_camera_post_shader(camera_handle, heat_handle)
            if not routed then return failed("thermal routing", why) end
        end
    end
    if last_mode ~= mode_idx or last_strength ~= shader_intensity then
        if (last_mode == 4) ~= thermal then
            local old = if thermal then shader_handle else heat_handle
            local off, why = render_fx.update_post_shader_uniforms(old, { 0, 0, 0, 0 }, false)
            if not off then return failed("disable previous pass", why) end
        end
        local gain = if mode_idx == 2 then 2.5 * shader_intensity else 0
        local vis_ok, why = render_fx.set_camera_vision(camera_handle, thermal, gain)
        if not vis_ok then return failed("camera vision", why) end
    end

    local rim = 0.17 + (1 - ads) * 0.33
    local visible = ads >= 0.53
    if last_mode ~= mode_idx or last_strength ~= shader_intensity or last_style ~= reticle_id
        or last_visible ~= visible or math.abs(rim - last_rim) > 0.0001 then
        local style = 1
        for i, r in ipairs(RETICLE_STYLES) do
            if r.id == reticle_id then style = i end
        end
        local pass = if thermal then heat_handle else shader_handle
        local u_ok, why = render_fx.update_post_shader_uniforms(pass,
            { mode_idx - 1, shader_intensity, 1.0, rim, style, if visible then 1 else 0, 0, 0 }, true)
        if not u_ok then return failed("lens uniforms", why) end
        last_mode, last_strength, last_rim = mode_idx, shader_intensity, rim
        last_style, last_visible = reticle_id, visible
    end

    return true
end

sync_config_panel_values = function()
    if not config_panel or not config_open then return end
    local function set(id: string, kind: string, value: any)
        ui_menus.set_widget_value(config_panel, id, { kind = kind, value = value })
    end
    set("ads_toggle", "toggle", ads_enabled)
    set("zoom_slider", "slider", zoom_idx)
    set("mode_list", "list-selection", VISION_MODES[mode_idx].id)
    set("reticle_list", "list-selection", reticle_id)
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
        labels = { "Optic & ADS", "Vision & Reticle" },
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
        grid_span = 2,
        label = "3D optics on scoped guns [B]",
        checked = ads_enabled,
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
        label = "Close Settings [O]",
        enabled = true,
        accent = false,
    })

    -- TAB 1: Vision & Reticle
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
            { id = "nvg", label = "Night Vision", sublabel = "Low-light exposure gain", badge = "NVG" },
            { id = "amber", label = "Amber Optic", sublabel = "Optional Mojave amber rangefinder tint", badge = "AMB" },
            { id = "thermal", label = "Thermal", sublabel = "Depth-tested heat signatures", badge = "IR" },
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
        label = "Vision Strength (%)",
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
        label = "Cycle Vision Mode [N]",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(p, {
        widget_id = "reset_btn",
        kind = "button",
        parent_tab = 1,
        order = 30,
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
    ads_enabled = not ads_enabled
    sync_config_panel_values()
end

function on_init()
    read_config()
    log.info("B42 optics 0.5.0 ready | ADS | B toggle scoped ADS | O settings | N vision | wheel or Z zoom")
    input.register_action("dual_scope_toggle", "KeyB")
    input.register_action("dual_scope_zoom", "KeyZ")
    input.register_action("dual_scope_in", "MouseWheelUp")
    input.register_action("dual_scope_out", "MouseWheelDown")
    input.register_action("dual_scope_mode", "KeyN")
    input.register_action("dual_scope_config", "KeyO")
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

function on_call(id: number, _args: { any }, _ctx: any)
    if id == fn_toggle then
        toggle_scope()
        return if ads_enabled then "scoped guns only" else "disabled"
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
        demo_time, demo_stage = 0, 0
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
    elseif scope_active and not config_open and string.sub(action, 1, 11) == "dual_scope_" then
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
        if id == "ads_toggle" then ads_enabled = ev.int_value ~= 0 end
    elseif kind == "slider-changed" then
        if id == "zoom_slider" then set_zoom(clamp(math.round(ev.float_value), 1, #ZOOM_TIERS)) end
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
            ads_enabled = true
            zoom_idx, mode_idx, shader_intensity, reticle_id = 2, 1, 0.88, "mil-dot"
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
    local dt = clamp(data.dt, 0, 0.1)
    retry_in = math.max(0, retry_in - dt)
    step_demo(dt)

    -- Watch first-person weapon (ref 0x14) from the first tick even before aiming.
    local model: SceneModel? = scene.model(PLAYER)
    local view: View? = input_camera.player_view()
    local was_active = scope_active

    -- Never activate or suppress on unscoped/bare weapons or when ADS 3D optics are toggled off.
    local can_use = ads_enabled
        and view ~= nil
        and view.has_scope
        and view.weapon_drawn
        and model ~= nil
        and model.scoped
        and model.drawn
        and model.optic ~= nil

    if not can_use then
        stow(false)
    elseif retry_in <= 0 then
        local m = model :: SceneModel
        local v = view :: View
        local optic_node: SceneNode? = scene.node(m.id, m.optic :: string)
        if not optic_node then
            stow(false)
        else
            local node = optic_node :: SceneNode
            local ads = clamp((v.aim_blend - ADS_START) / (1 - ADS_START), 0, 1)
            local cam_rot = basis_to_game_quat(v.right, v.forward, v.up)
            if v.is_aiming and ads > 0 then
                if not activate_ads(v, m, node, dt, ads) or not set_controls(true) then
                    stow(false)
                    retry_in = 0.5
                else
                    scope_active = true
                    project_reticle(node, m.radius, ads, range_to(v, dt))
                end
            else
                -- Pre-bind on scoped weapon while stowed; engine gates camera/disc off until ADS.
                if not ensure_optic_bound(m, v.eye, cam_rot, 45.0) then
                    stow(false)
                    retry_in = 0.5
                else
                    stow(true)
                end
            end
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
    if resolution ~= rtt_resolution or hz ~= rtt_update_hz then
        stow(false)
    elseif not ads_enabled then
        stow(false)
    end
    sync_config_panel_values()
end

-- Owner retirement automatically releases bindings, HUD suppression, and RTT handles.
