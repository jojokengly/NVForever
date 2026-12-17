//! Draws Code Mods 0.4 `greybox` solids (docs/design/code-mods-0.4-animation.md §34):
//! boxes in one flat colour each. Their collision is `nvf_play::codemod_p4a`'s
//! (`sync_greybox_colliders`).

use bevy::prelude::*;
use nvf_play::codemod_p4a::Phase4aBridge;
use nvf_play::space;

/// The drawn solids, rebuilt whenever the mods' solids change (rarely: a mod builds a
/// level once).
#[derive(Resource, Default)]
pub struct GreyboxVisuals {
    rev: Option<u64>,
    entities: Vec<Entity>,
}

/// Marks a drawn `greybox` solid.
#[derive(Component)]
pub struct GreyboxSolidVisual;

pub fn draw_greybox(
    mut commands: Commands,
    bridge: Option<Res<Phase4aBridge>>,
    mut state: ResMut<GreyboxVisuals>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let Some(bridge) = bridge else { return };
    let (rev, solids) = bridge.solids();
    if state.rev == Some(rev) {
        return;
    }
    state.rev = Some(rev);
    for e in state.entities.drain(..) {
        commands.entity(e).try_despawn();
    }
    let mut by_color: Vec<([f32; 3], Handle<StandardMaterial>)> = Vec::new();
    for (_, s) in solids {
        let size: [f32; 3] = std::array::from_fn(|i| s.max[i] - s.min[i]);
        let center: [f32; 3] = std::array::from_fn(|i| (s.min[i] + s.max[i]) * 0.5);
        // Game (x, y, z) is Bevy (x, z, -y): the box's sides swap y and z.
        let mesh = meshes.add(Cuboid::new(size[0], size[2], size[1]));
        let material = match by_color.iter().find(|(c, _)| *c == s.color) {
            Some((_, m)) => m.clone(),
            None => {
                let m = materials.add(StandardMaterial {
                    base_color: Color::srgb(s.color[0], s.color[1], s.color[2]),
                    perceptual_roughness: 0.85,
                    ..default()
                });
                by_color.push((s.color, m.clone()));
                m
            }
        };
        let e = commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_translation(space::to_bevy(center)),
                Visibility::Inherited,
                GreyboxSolidVisual,
            ))
            .id();
        state.entities.push(e);
    }
}
