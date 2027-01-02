//! Shared fixtures exercise the same projector as the host.
use crate::projection::*;
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use nvf_play::pipboy::{Frame, Page, PipBoy, PipBoyAid, PipBoyInput, PipBoyScreen, CANVAS};
use nvf_play::PlayerCamera;
use std::sync::Arc;

/// A square 2 x 2 facing +Z about its origin, uv 0..1.
pub fn square() -> Arc<Mesh> {
    let mut m = Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::default());
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]]);
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    m.insert_indices(bevy::mesh::Indices::U16(vec![0, 1, 2, 0, 2, 3]));
    Arc::new(m)
}

/// Projection/command fixture supplies an explicit on-model screen. It does
/// not run show_screen or claim first-person body/wear ownership coverage.
pub fn model_control_fixture() -> App {
    let mut app=App::new();
    let mut pip=PipBoy::default(); pip.phase=nvf_play::pipboy::Phase::Up; pip.page=Page::Items;
    app.init_resource::<PipBoyAid>().init_resource::<Assets<SkinnedMeshInverseBindposes>>()
        .init_resource::<ButtonInput<MouseButton>>().add_message::<PipBoyInput>()
        .insert_resource(pip)
        .insert_resource(PipBoyScreen {image:Handle::default(),camera:Entity::PLACEHOLDER,on_model:true,pointer:None,scale:1.0})
        .add_systems(Update,follow_pointer.in_set(nvf_play::pipboy::PointerSet))
        .add_systems(Update,(|mut input:MessageReader<PipBoyInput>,mut pip:ResMut<PipBoy>| {
            for &command in input.read() {pip.apply(command);}
        }).in_set(nvf_play::PlaySet::Ui));
    app.world_mut().spawn((Window::default(),PrimaryWindow));
    let mut camera=Camera::default();
    camera.computed.clip_from_view=bevy::camera::CameraProjection::get_clip_from_view(&PerspectiveProjection::default());
    camera.computed.target_info=Some(bevy::camera::RenderTargetInfo {physical_size:UVec2::new(1280,960),scale_factor:1.0});
    app.world_mut().spawn((camera,GlobalTransform::IDENTITY,PlayerCamera));
    for page in Page::ALL {
        app.world_mut().spawn((PipBoyPart::Button(page),PartMesh(square()),GlobalTransform::from_translation(Vec3::new(page.index() as f32*3.0-3.0,-2.5,-10.0)),Visibility::Visible,InheritedVisibility::VISIBLE));
    }
    app.world_mut().spawn((PipBoyPart::Screen,PartMesh(square()),GlobalTransform::from(Transform::from_xyz(0.0,2.0,-10.0).with_scale(Vec3::new(3.0,2.0,1.0))),Visibility::Visible,InheritedVisibility::VISIBLE));
    app
}

pub fn attach_map_pointer_fixture(app:&mut App) {
    let mut authored=model_control_fixture();
    let rows={let world=authored.world_mut();let mut q=world.query::<(&PipBoyPart,&PartMesh,&GlobalTransform,&Visibility,&InheritedVisibility)>();
        q.iter(world).map(|(p,m,g,v,i)|(*p,PartMesh(m.0.clone()),*g,*v,*i)).collect::<Vec<_>>()};
    for row in rows {app.world_mut().spawn(row);}
    let mut camera=Camera::default();camera.computed.clip_from_view=bevy::camera::CameraProjection::get_clip_from_view(&PerspectiveProjection{fov:45f32.to_radians(),aspect_ratio:1.,..default()});
    camera.computed.target_info=Some(bevy::camera::RenderTargetInfo{physical_size:UVec2::splat(1000),scale_factor:1.});
    app.world_mut().spawn((camera,GlobalTransform::IDENTITY,PlayerCamera));
    app.init_resource::<Assets<SkinnedMeshInverseBindposes>>().init_resource::<crate::touch::pipboy_model::Geometry>()
        .add_systems(Update,follow_pointer.in_set(nvf_play::pipboy::PointerSet).before(nvf_play::pipboy::data::draw));
    {let mut pip=app.world_mut().resource_mut::<PipBoy>();pip.frame=Frame::Device;}
    app.world_mut().resource_mut::<PipBoyScreen>().on_model=true;
}
pub fn map_pointer_fixture_raw(app:&mut App,canvas:Vec2)->Vec2 {
    let world=app.world_mut();let mut parts=world.query::<(&PipBoyPart,&PartMesh,&GlobalTransform)>();
    let (_,mesh,global)=parts.iter(world).find(|(p,_,_)|**p==PipBoyPart::Screen).unwrap();
    let shape=pointer_pose(&mesh.0,None,global.to_matrix()).unwrap();let world_point=shape.at_uv(canvas/CANVAS*UV_EXTENT).unwrap();
    let mut q=world.query_filtered::<(&Camera,&GlobalTransform),With<PlayerCamera>>();let (c,g)=q.single(world).unwrap();c.world_to_viewport(g,world_point).unwrap()
}
