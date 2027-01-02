//! Shared CPU projection for physical pointers and touch, including map ownership.
use crate::seams::{BipedShape, FrameBipedMask};
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use nvf_play::pipboy::{AidTarget, Page, PipBoy, PipBoyAid, PipBoyInput, PipBoyScreen, CANVAS};
use nvf_play::PlayerCamera;
use std::sync::Arc;

/// The part of the screen's texture the canvas fills [observed, `pipboy_arm.rs` module docs in `nvforever`].
pub const UV_EXTENT: f32 = 0.8;

/// A part of the Pip-Boy model the menus use.
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub enum PipBoyPart {
    Screen,
    /// The lit copy of the screen (`ScreenLit:8`), hidden while the menus are on it.
    ScreenLit,
    /// The glare sheet (`glare:0`), drawn over the menus (`glare_material`).
    Glare,
    Glow(Page),
    /// A visible additive sibling. It follows the page without overriding script flags.
    GlowLayer(Page),
    Button(Page),
    /// The rad meter's needle (`RadNeedle:0`, `:1`), the tab knob and the scroll wheel
    /// (`pipboy_controls.rs`).
    Needle,
    TabKnob,
    ScrollKnob,
}
/// Where a spot of the screen's texture lies on the canvas.
pub fn canvas_point(uv: Vec2) -> Option<Vec2> {
    let p = uv / UV_EXTENT * CANVAS;
    (p.x >= 0.0 && p.y >= 0.0 && p.x < CANVAS.x && p.y < CANVAS.y).then_some(p)
}

#[derive(Resource, Default, PartialEq)]
pub struct ModelScreenClaim(pub Option<Entity>);

/// A Pip-Boy part's mesh as loaded (positions, texture coordinates, joints), kept on the
/// CPU: the drawn mesh lives on the GPU only, and Bevy's mesh ray casts do not skin.
#[derive(Component, Clone)]
pub struct PartMesh(pub Arc<Mesh>);


/// A shape posed in the world: its triangles' corners and texture coordinates.
pub struct Posed {
    pub points: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub triangles: Vec<[usize; 3]>,
}

impl Posed {
    /// Pose `mesh`: skinned by `joints` (each joint's world matrix times its inverse bind
    /// pose, as Bevy's skinning does), else placed by `world`.
    pub fn new(mesh: &Mesh, joints: Option<&[Mat4]>, world: Mat4) -> Option<Posed> {
        let Some(VertexAttributeValues::Float32x3(pos)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { return None };
        let uvs: Vec<Vec2> = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
            Some(VertexAttributeValues::Float32x2(uv)) => uv.iter().map(|u| Vec2::from_array(*u)).collect(),
            _ => return None,
        };
        let skin = joints.and_then(|j| match (mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX), mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT)) {
            (Some(VertexAttributeValues::Uint16x4(ji)), Some(VertexAttributeValues::Float32x4(jw))) => Some((j, ji, jw)),
            _ => None,
        });
        let points = pos
            .iter()
            .enumerate()
            .map(|(v, p)| {
                let p = Vec3::from_array(*p);
                match skin {
                    Some((j, ji, jw)) => {
                        let mut m = Mat4::ZERO;
                        for k in 0..4 {
                            if let Some(joint) = j.get(ji[v][k] as usize) {
                                m += *joint * jw[v][k];
                            }
                        }
                        m.transform_point3(p)
                    }
                    None => world.transform_point3(p),
                }
            })
            .collect();
        let triangles = match mesh.indices() {
            Some(i) => {
                let i: Vec<usize> = i.iter().collect();
                i.as_chunks::<3>().0.to_vec()
            }
            None => (0..pos.len() / 3).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect(),
        };
        Some(Posed { points, uvs, triangles })
    }

    /// The nearest triangle the ray meets, both faces: the distance along the ray and the
    /// texture coordinates there.
    pub fn hit(&self, origin: Vec3, dir: Vec3) -> Option<(f32, Vec2)> {
        let mut best: Option<(f32, Vec2)> = None;
        for &[a, b, c] in &self.triangles {
            let (pa, pb, pc) = (self.points[a], self.points[b], self.points[c]);
            let (e1, e2) = (pb - pa, pc - pa);
            let h = dir.cross(e2);
            let det = e1.dot(h);
            if det.abs() < 1e-9 {
                continue;
            }
            let s = origin - pa;
            let u = s.dot(h) / det;
            let q = s.cross(e1);
            let v = dir.dot(q) / det;
            let t = e2.dot(q) / det;
            if u < 0.0 || v < 0.0 || u + v > 1.0 || t <= 0.0 || best.is_some_and(|(d, _)| d <= t) {
                continue;
            }
            best = Some((t, self.uvs[a] * (1.0 - u - v) + self.uvs[b] * u + self.uvs[c] * v));
        }
        best
    }

    /// The point of the shape at texture coordinates `uv`, if some triangle covers them.
    pub fn at_uv(&self, uv: Vec2) -> Option<Vec3> {
        self.triangles.iter().find_map(|&[a, b, c]| {
            // Widen before subtracting or multiplying finite UVs from mod meshes.
            let (ta, tb, tc) = (self.uvs[a].as_dvec2(), self.uvs[b].as_dvec2(), self.uvs[c].as_dvec2());
            let (e1, e2, p) = (tb - ta, tc - ta, uv.as_dvec2() - ta);
            let det = e1.perp_dot(e2);
            if det.abs() < 1e-12 {
                return None;
            }
            let u = p.perp_dot(e2) / det;
            let v = e1.perp_dot(p) / det;
            (u >= 0.0 && v >= 0.0 && u + v <= 1.0).then(|| {
                self.points[a] * (1.0 - u - v) as f32 + self.points[b] * u as f32 + self.points[c] * v as f32
            })
        })
    }

    /// The middle of the shape's corners.
    /// The shape's normal: the sum of its triangles' normals (the areas weigh them), not unit length.
    pub fn normal(&self) -> Vec3 {
        self.triangles.iter().map(|&[a, b, c]| (self.points[b] - self.points[a]).cross(self.points[c] - self.points[a])).sum()
    }

    pub fn middle(&self) -> Option<Vec3> {
        (!self.points.is_empty()).then(|| self.points.iter().sum::<Vec3>() / self.points.len() as f32)
    }
}

/// Follow the window's pointer onto the model: where it lies on the screen goes to the
/// menus (`PipBoyScreen::pointer`); a click on a button shows its page. The pointer on a
/// button does nothing else: the button's light follows the page shown. The shapes are
/// posed as the arm's bones hold them this frame. The test aid's target (`PipBoyAid`)
/// stands in for the window's pointer. A window pointer asleep under the controller
/// (`nvf_play::pad::pointer`, #2310) is on nothing.
pub fn pointer_pose(mesh: &Mesh, joints: Option<&[Mat4]>, world: Mat4) -> Option<Posed> {
    if mesh.primitive_topology()!=bevy::render::render_resource::PrimitiveTopology::TriangleList || !world.is_finite() || !world.row(3).abs_diff_eq(Vec4::W,1e-6) {return None;}
    let Some(VertexAttributeValues::Float32x3(positions))=mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {return None};
    let Some(VertexAttributeValues::Float32x2(uvs))=mesh.attribute(Mesh::ATTRIBUTE_UV_0) else {return None};
    if positions.is_empty() || positions.len()!=uvs.len() || !positions.iter().flatten().all(|v|v.is_finite()) || !uvs.iter().flatten().all(|v|v.is_finite()) {return None;}
    if mesh.indices().is_some_and(|indices| !indices.len().is_multiple_of(3) || indices.iter().any(|i|i>=positions.len())) {return None;}
    if let Some(joints)=joints {
        let Some(VertexAttributeValues::Uint16x4(indices))=mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX) else {return None};
        let Some(VertexAttributeValues::Float32x4(weights))=mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT) else {return None};
        if indices.len()!=positions.len() || weights.len()!=positions.len() || !joints.iter().all(|m|m.is_finite()) {return None;}
        if indices.iter().zip(weights).any(|(index,weight)|index.iter().zip(weight).any(|(i,w)|!w.is_finite() || (*w!=0.0 && usize::from(*i)>=joints.len()))) {return None;}
        for (index,weight) in indices.iter().zip(weights) {
            let mut matrix=Mat4::ZERO;
            for k in 0..4 {if let Some(joint)=joints.get(usize::from(index[k])) {matrix+=*joint*weight[k];}}
            if !matrix.is_finite() || !matrix.row(3).abs_diff_eq(Vec4::W,1e-6) {return None;}
        }
    }
    let shape=Posed::new(mesh,joints,world)?;
    shape.points.iter().all(|p|p.is_finite()).then_some(shape)
}

pub fn touch_canvas(cam:&Camera,at:&GlobalTransform,posed:&[(PipBoyPart,Posed,bool)],position:Vec2)->Option<Vec2> {
    let ray=cam.viewport_to_world(at,position).ok()?;
    let hit=posed.iter().filter(|(_,_,visible)|*visible).filter_map(|(part,mesh,_)|
        mesh.hit(ray.origin,Vec3::from(ray.direction)).map(|(distance,uv)|(distance,*part,uv)))
        .min_by(|a,b|a.0.total_cmp(&b.0));
    match hit {Some((_,PipBoyPart::Screen,uv))=>canvas_point(uv),_=>None}
}
#[cfg(any(target_os="android",test,feature="test-support"))]
type MapPublication<'w,'s> = (
    Option<ResMut<'w,nvf_play::pipboy::data::touch_map::TouchMap>>,
    Option<Res<'w,nvf_play::touch_safe_area::SafeInsets>>,Option<Res<'w,UiScale>>,
    Option<Res<'w,nvf_play::pipboy::touch_presentation::PipBoySize>>,
    Query<'w,'s,Entity,With<PrimaryWindow>>,
    Query<'w,'s,(Entity,&'static PipBoyPart)>,
);
pub type PointerParts<'w, 's> = Query<'w, 's, (Entity, &'static PipBoyPart, &'static PartMesh, Ref<'static, GlobalTransform>, Option<&'static SkinnedMesh>, Option<&'static BipedShape>)>;

// BodySet can rebuild or reveal the arm before PostUpdate propagates visibility.
// A biped override still stores the underlying visibility until that same stage.
pub fn live_visibility<'a>(
    mut entity: Entity,
    mask: u32,
    get: impl Fn(Entity) -> Option<(Visibility, Option<&'a ChildOf>, Option<&'a BipedShape>)>,
) -> bool {
    while let Some((visibility, parent, shape)) = get(entity) {
        if shape.is_some_and(|shape| shape.hidden(mask)) {
            return false;
        }
        match shape.and_then(BipedShape::unmasked_visibility).unwrap_or(visibility) {
            Visibility::Visible => return true,
            Visibility::Hidden => return false,
            Visibility::Inherited => match parent {
                Some(parent) => entity = parent.parent(),
                None => return true,
            },
        }
    }
    true
}

type DeviceShapeVisibility = (
    &'static Visibility, Option<&'static ChildOf>, Option<&'static BipedShape>,
);

#[derive(bevy::ecs::system::SystemParam)]
pub struct DeviceVisibility<'w, 's> {
    mask: Option<Res<'w, FrameBipedMask>>,
    parts: Query<'w, 's, DeviceShapeVisibility>,
}

impl DeviceVisibility<'_, '_> {
    pub fn visible_or_unmeasured(&self, entity: Entity) -> bool {
        live_visibility(entity, self.mask(), |e| self.parts.get(e).ok().map(|(v, p, s)| (*v, p, s)))
    }

    pub fn mask(&self) -> u32 {
        self.mask.as_deref().map_or(0, |mask| mask.0)
    }

    pub fn visible(&self, entity: Entity) -> bool {
        self.parts.contains(entity) && self.visible_or_unmeasured(entity)
    }
}

pub type PointerPoseInputs<'w, 's> = (Query<'w, 's, Ref<'static, GlobalTransform>>, DeviceVisibility<'w, 's>);
type TouchPointerInput<'w> = (Option<Res<'w,nvf_play::pipboy::PointerPresentationChanged>>, Option<Res<'w,nvf_play::pad::pointer::PadPointer>>, Option<ResMut<'w,nvf_play::pipboy::touch_items::TouchItems>>, Option<Res<'w,nvf_play::ui_pointer::TouchUiCapture>>);
#[allow(clippy::too_many_arguments)]
pub fn follow_pointer(
    (pip, app): (Res<PipBoy>, Option<Res<nvf_play::codemod_hooks::CodemodFxHooks>>),
    glance: Option<Res<nvf_play::pipboy::glance::Glance>>,
    screen: Option<ResMut<PipBoyScreen>>,
    cams: Query<(Entity, &Camera, &GlobalTransform, &bevy::camera::RenderTarget), With<PlayerCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    parts: PointerParts<'_, '_>,
    (globals, visibility): PointerPoseInputs<'_, '_>,
    binds: Res<Assets<SkinnedMeshInverseBindposes>>,
    mouse: nvf_play::pad::ActionButtons<MouseButton>,
    mut aid: ResMut<PipBoyAid>,
    mut aid_over: Local<Option<Page>>,
    claim: Option<Res<ModelScreenClaim>>,
    mut out: MessageWriter<PipBoyInput>,
    (changed, pad_pointer, mut touch, overlay): TouchPointerInput<'_>,
    #[cfg(any(target_os = "android", test, feature = "test-support"))] mut geometry: Option<ResMut<crate::touch::pipboy_model::Geometry>>,
    #[cfg(any(target_os="android",test,feature="test-support"))] (mut map,map_safe,map_ui,map_size,map_windows,map_parts):MapPublication<'_,'_>,
) {
    #[cfg(any(target_os = "android", test, feature = "test-support"))]
    if let Some(geometry) = geometry.as_deref_mut() { *geometry = default(); }
    let mask = visibility.mask();
    let slot_hidden = |shape: Option<&BipedShape>| shape.is_some_and(|shape| shape.hidden(mask));
    #[cfg(any(target_os="android",test,feature="test-support"))]
    let map_active=pip.phase==nvf_play::pipboy::Phase::Up && pip.page==Page::Data && pip.tab()<=1
        && screen.as_ref().is_some_and(|s|s.on_model && pip.frame==nvf_play::pipboy::Frame::Device);
    #[cfg(any(target_os="android",test,feature="test-support"))]
    if screen.is_none() || (screen.as_ref().is_some_and(|s|nvf_play::pipboy::pointer_source(pip.frame,s.on_model)==nvf_play::pipboy::PointerSource::Device) && !map_active) {
        if let Some(map)=map.as_deref_mut(){map.publish(None);}
    }

    let mouse = mouse.snapshot();
    let Some(mut screen) = screen else { return };
    let was_over = aid_over.take();
    // The flat image has the pointer otherwise: never both (`pipboy::pointer_source`).
    if nvf_play::pipboy::pointer_source(pip.frame, screen.on_model) != nvf_play::pipboy::PointerSource::Device {
        return;
    }
    screen.pointer = None;
    if !pip.live && app.is_some_and(|b| b.captured_owner(true).is_some()) {
        return;
    }
    // The glance's screen takes the pointer as the full Pip-Boy's does.
    if !pip.open() && !glance.as_deref().is_some_and(|g| g.open()) {
        return;
    }
    let (Ok((camera_entity, cam, at, _map_target)), Ok(window)) = (cams.single(), windows.single()) else {
        #[cfg(any(target_os="android",test,feature="test-support"))]
        if let Some(map)=map.as_deref_mut(){map.publish(None);}
        return;
    };
    #[cfg(any(target_os = "android", test, feature = "test-support"))]
    let mut admitted = Vec::new();
    #[cfg(any(target_os = "android", test, feature = "test-support"))]
    let model_presented = map_windows.single().ok().is_some_and(|primary|
        crate::touch::pipboy_model::Geometry::camera_presented(cam, _map_target, primary));
    let owns_screen = |entity| claim.as_ref().is_none_or(|claim| claim.0 == Some(entity));
    let posed: Vec<(PipBoyPart, Posed, bool)> = parts
        .iter()
        .filter(|(_, p, ..)| matches!(p, PipBoyPart::Screen | PipBoyPart::Button(_)) || (cfg!(any(target_os = "android", test, feature = "test-support")) && matches!(p, PipBoyPart::ScrollKnob)))
        .filter(|(entity, part, _, _, _, shape)| {
            !slot_hidden(*shape) && (**part != PipBoyPart::Screen || owns_screen(*entity))
        })
        .filter_map(|(entity, p, mesh, gt, skin, _)| {
            #[cfg(any(target_os = "android", test, feature = "test-support"))]
            let shape = {
                // Touch projection requires a complete pose for every skinned part.
                let joints = if let Some(s) = skin {
                    let inv = binds.get(&s.inverse_bindposes)?;
                    if inv.len() != s.joints.len() || inv.is_empty() { return None; }
                    let pose: Vec<Mat4> = s.joints.iter().zip(inv.iter()).map(|(j, ib)| globals.get(*j).ok().map(|g| g.to_matrix() * *ib)).collect::<Option<_>>()?;
                    if !pose.iter().all(|m| m.is_finite()) { return None; }
                    Some(pose)
                } else { None };
                pointer_pose(&mesh.0, joints.as_deref(), gt.to_matrix())?
            };
            #[cfg(not(any(target_os = "android", test, feature = "test-support")))]
            let shape = {
                let joints: Option<Vec<Mat4>> = skin.and_then(|s| {
                    let inv = binds.get(&s.inverse_bindposes)?;
                    s.joints.iter().zip(inv.iter()).map(|(j, ib)| globals.get(*j).ok().map(|g| g.to_matrix() * *ib)).collect()
                });
                Posed::new(&mesh.0, joints.as_deref(), gt.to_matrix())?
            };
            let touch_visible = cam.is_active && visibility.visible(entity);
            #[cfg(any(target_os = "android", test, feature = "test-support"))]
            if touch_visible && model_presented {
                if let Some(bounds) = crate::touch::pipboy_model::Geometry::projected_bounds(cam, at, &shape.points, window.resolution.size()) {
                    let triangles = if *p == PipBoyPart::Screen {
                        shape.triangles.iter().filter_map(|[a,b,c]| Some([
                            cam.world_to_viewport(at, *shape.points.get(*a)?).ok()?,
                            cam.world_to_viewport(at, *shape.points.get(*b)?).ok()?,
                            cam.world_to_viewport(at, *shape.points.get(*c)?).ok()?,
                        ])).collect()
                    } else { Vec::new() };
                    admitted.push((entity, *p, bounds, triangles));
                }
            }
            #[cfg(not(any(target_os = "android", test, feature = "test-support")))]
            let _ = camera_entity;
            Some((*p, shape, touch_visible))
        })
        .collect();
    #[cfg(any(target_os = "android", test, feature = "test-support"))]
    if let Some(geometry) = geometry.as_deref_mut() {
        use crate::touch::pipboy_model::ButtonTarget;
        geometry.size = window.resolution.size();
        geometry.image = Some(screen.image.id());
        geometry.page = Some(pip.page);
        geometry.tab = pip.tab();
        geometry.camera = Some(camera_entity);
        for (entity, part, bounds, triangles) in admitted {
            geometry.entities.push(entity);
            match part {
                PipBoyPart::Button(page) => {
                    if let Some(old) = geometry.buttons.iter_mut().find(|b| b.page == page) {
                        old.bounds = old.bounds.union(bounds);
                    } else { geometry.buttons.push(ButtonTarget { page, bounds }); }
                }
                PipBoyPart::ScrollKnob => geometry.knob = Some(geometry.knob.map_or(bounds, |old| old.union(bounds))),
                PipBoyPart::Screen => { geometry.screen = Some(geometry.screen.map_or(bounds, |old| old.union(bounds))); geometry.screen_triangles.extend(triangles); }
                _ => {}
            }
        }
        geometry.entities.sort_unstable();
        geometry.entities.dedup();
    }
    // Where the pointer is: the test aid's target, else the window's pointer.
    let target = aid.target.and_then(|t| {
        let world = match t {
            AidTarget::Button(page) => posed.iter().find(|(p, _, visible)| *visible && *p == PipBoyPart::Button(page)).and_then(|(_, s, _)| s.middle()),
            AidTarget::Canvas(c) => posed.iter().find(|(p, _, visible)| *visible && *p == PipBoyPart::Screen).and_then(|(_, s, _)| s.at_uv(c / CANVAS * UV_EXTENT)),
        }?;
        cam.world_to_viewport(at, world).ok()
    });
    if aid.target.is_some() && target.is_none() {
        warn!("test aid: pipboy target {:?} is not in view", aid.target);
    }
    if let Some(touch) = touch.as_deref_mut() {
        touch.project(|position|touch_canvas(cam,at,&posed,position));
    }
    let sleeping = nvf_play::pad::pointer::asleep(pad_pointer.as_deref());
    let cursor = if overlay.as_ref().is_some_and(|o| o.pointer_suppressed()) { None }
        else if aid.target.is_some() { target } else { window.cursor_position().filter(|_| !sleeping) };
    if let Some(ray) = cursor.and_then(|c| cam.viewport_to_world(at, c).ok()) {
    let (origin, dir) = (ray.origin, Vec3::from(ray.direction));
    let hit = posed.iter().filter(|(_, _, visible)| *visible).filter_map(|(p, s, _)| s.hit(origin, dir).map(|(t, uv)| (t, *p, uv))).min_by(|a, b| a.0.total_cmp(&b.0));
    let clicked = !changed.as_ref().is_some_and(|changed| changed.0)
        && (mouse.just_pressed(MouseButton::Left) || (aid.click == 3 && matches!(aid.target, Some(AidTarget::Button(_)))));
    match hit {
        Some((_, PipBoyPart::Screen, uv)) => screen.pointer = canvas_point(uv),
        Some((_, PipBoyPart::Button(page), _)) => {
            if aid.target.is_some() {
                // What the hover-only smoke step needs said: the pointer did reach it.
                if was_over != Some(page) {
                    info!("test aid: the pointer on the {} button", page.log_title());
                }
                *aid_over = Some(page);
            }
            if clicked {
                info!("pipboy: the {} button pressed", page.log_title());
                out.write(PipBoyInput::Page(page));
                if aid.click == 3 {
                    aid.click = 0;
                }
            }
        }
        _ => {}
    }
    }
    #[cfg(any(target_os="android",test,feature="test-support"))]
    if let Some(map)=map.as_deref_mut() {
        use nvf_play::pipboy::data::touch_map::{Presentation,Projection,ProjectionStamp};
        let projection=(|| {
            if pip.phase!=nvf_play::pipboy::Phase::Up || pip.page!=Page::Data || pip.tab()>1
                || !posed.iter().any(|(part,_,visible)|*part==PipBoyPart::Screen && *visible) {return None;}
            let live=geometry.as_deref()?;
            if live.screen.is_none() || map_parts.iter().any(|(entity,part)|
                matches!(part,PipBoyPart::Screen|PipBoyPart::Button(_)|PipBoyPart::ScrollKnob)
                && (*part != PipBoyPart::Screen || owns_screen(entity))
                && visibility.visible(entity) && !live.entities.contains(&entity)) {return None;}
            let stamp=ProjectionStamp::new(map_windows.single().ok()?,window,&screen,true,Presentation {
                safe:map_safe.as_deref().copied().unwrap_or_default(),menu:nvf_play::interface::unit_scale(),
                ui:map_ui.as_deref().map_or(1.0,|s|s.0),size:map_size.as_deref().map_or(1.0,nvf_play::pipboy::touch_presentation::PipBoySize::ratio),
            }).with_camera(camera_entity,cam,_map_target)?;
            let camera=cam.clone();let at=*at;
            // Existing CPU pose ownership moves once; no vertex/triangle clone
            // and no retained projection history. Physical pointer ran above.
            Projection::new(stamp,move|point|touch_canvas(&camera,&at,&posed,point))
        })();
        map.publish(projection);
    }
}
