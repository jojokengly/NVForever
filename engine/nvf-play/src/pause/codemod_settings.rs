//! Package rows in the Code Mods tab. Only these rows belong to codemods.ini.

use super::*;
use crate::codemod_hooks::{CodemodLaunchHooks as Launch, CodemodSettingsRowKind as Kind};
pub(super) use crate::codemod_hooks::CodemodSettingsRowView as Row;

pub(super) use crate::settings_view::CODE_MODS_TAB as TAB;
pub(super) const SCOPE: SettingsScope = SettingsScope::Tab(TAB);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Panel {
    modal: Option<Modal>,
    status: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Modal {
    Permission {
        id: String,
        permissions: String,
        confirm: bool,
    },
    NetworkApproval {
        id: String,
        hosts: String,
        signature: String,
        confirm: bool,
    },
    Edit {
        id: String,
        key: String,
        value: String,
        confirm: bool,
    },
}

pub(super) fn rows(launch: &Launch) -> Vec<Row> {
    launch.0.settings_rows()
}

impl Panel {
    pub(super) fn editing(&self) -> bool {
        matches!(self.modal, Some(Modal::Edit { .. }))
    }

    pub(super) fn modal_open(&self) -> bool { self.modal.is_some() }

    pub(super) fn activate_row(&mut self, launch: &Launch, i: usize, commands: &mut Commands) {
        if let Some(row) = rows(launch).get(i).filter(|row| row.available) {
            self.status = None;
            self.activate(launch, row, commands);
        }
    }

    pub(super) fn note(&self, row: &Row) -> String {
        let mut note = row.detail.clone();
        if let Some(status) = self.status {
            note.push('\n');
            note.push_str(tr(status));
        }
        note
    }

    fn activate(&mut self, launch: &Launch, row: &Row, commands: &mut Commands) {
        let id = row.id.clone();
        match row.kind {
            Kind::Package { enabled: false } => {
                let permissions = launch.0.permissions_for(&id);
                self.modal = Some(Modal::Permission {
                    id,
                    permissions,
                    confirm: false,
                });
            }
            Kind::Package { enabled: true } => queue_enable(commands, id, None),
            Kind::NetworkApproval { approved: false } => {
                if let Some((hosts, signature)) = launch.0.network_approval_info(&id) {
                    self.modal = Some(Modal::NetworkApproval {
                        id,
                        hosts,
                        signature,
                        confirm: false,
                    });
                }
            }
            Kind::NetworkApproval { approved: true } => queue_network_approval(commands, id, None),
            Kind::Bool => {
                queue_config(
                    commands,
                    id,
                    row.key.clone().unwrap(),
                    (row.value != "true").to_string(),
                );
            }
            Kind::Text | Kind::Int | Kind::Float => {
                self.modal = Some(Modal::Edit {
                    id,
                    key: row.key.clone().unwrap(),
                    value: row.value.clone(),
                    confirm: true,
                });
            }
        }
    }

    pub(super) fn modal_input(
        &mut self,
        pressed: &Pressed,
        clicked: Option<PauseButton>,
        typed: &[SearchKey],
        commands: &mut Commands,
    ) {
        let Some(mut modal) = self.modal.take() else {
            return;
        };
        let confirm = match &mut modal {
            Modal::Permission { confirm, .. } | Modal::NetworkApproval { confirm, .. } => confirm,
            Modal::Edit { value, confirm, .. } => {
                for key in typed {
                    match key {
                        SearchKey::Text(text) if value.len() + text.len() <= 4096 => {
                            value.push_str(text)
                        }
                        SearchKey::Backspace => {
                            value.pop();
                        }
                        _ => {}
                    }
                }
                confirm
            }
        };
        let answer = match clicked {
            Some(PauseButton::CodeModsAnswer(answer)) => Some(answer),
            _ if pressed.just(KeyCode::Escape) => Some(false),
            _ if pressed.any([KeyCode::Enter, KeyCode::NumpadEnter]) => Some(*confirm),
            _ if pressed.any([KeyCode::Tab, KeyCode::ArrowLeft, KeyCode::ArrowRight]) => {
                *confirm = !*confirm;
                None
            }
            _ => None,
        };
        match (answer, modal) {
            (None, modal) => self.modal = Some(modal),
            (Some(false), _) => {}
            (
                Some(true),
                Modal::Permission {
                    id, permissions, ..
                },
            ) => queue_enable(commands, id, Some(permissions)),
            (
                Some(true),
                Modal::NetworkApproval { id, signature, .. },
            ) => queue_network_approval(commands, id, Some(signature)),
            (Some(true), Modal::Edit { id, key, value, .. }) => {
                queue_config(commands, id, key, value)
            }
        }
    }
}

fn queue_enable(commands: &mut Commands, id: String, approved: Option<String>) {
    commands.queue(move |world: &mut World| {
        let Some(hooks) = world.get_resource::<Launch>().cloned() else { return };
        let (result, applied) = hooks.0.set_enabled_in_world(world, &id, approved.as_deref());
        let message = if applied {
            "Code mod selection applied."
        } else {
            "Code mod selection applies on the next game load or new game."
        };
        report(world, result, message);
    });
}

pub(super) fn queue_config(commands: &mut Commands, id: String, key: String, value: String) {
    commands.queue(move |world: &mut World| {
        let Some(hooks) = world.get_resource::<Launch>().cloned() else { return };
        let result = hooks.0.change_config_in_world(world, &id, &key, &value);
        report(world, result, "Code mod setting saved.");
    });
}

fn queue_network_approval(commands: &mut Commands, id: String, signature: Option<String>) {
    commands.queue(move |world: &mut World| {
        let Some(hooks) = world.get_resource::<Launch>().cloned() else { return };
        let result = hooks.0.set_network_approved_in_world(world, &id, signature.as_deref());
        report(world, result, "Code mod setting saved.");
    });
}

fn report(world: &mut World, result: std::io::Result<()>, success: &'static str) {
    let status = match result {
        Ok(()) => success,
        Err(error) => {
            warn!("codemod[settings]: {error}");
            "Could not save the code mod change. Check the setting's type and bounds."
        }
    };
    world.resource_mut::<PauseView>().code_mods.status = Some(status);
}

pub(super) fn draw_row(root: &mut ChildSpawnerCommands, f: &Faces, lb: ListBox, row: &Row, i: usize, y: f32, selected: bool) {
    let value = match row.kind {
        Kind::Bool => tr(if row.value == "true" { "On" } else { "Off" }),
        _ => &row.value,
    };
    let value_room = (lb.width * 0.36).max(1.0);
    let value = fit_text(|t| f.entry.font.width(t), value, value_room);
    let label = fit_text(
        |t| f.entry.font.width(t),
        &row.label,
        lb.width - value_room - 32.0,
    );
    let shade = color(if row.available {
        Shade::Bright
    } else {
        Shade::Dim
    });
    let node = boxed(
        from_middle(lb.left, y, lb.width, OPTION_ROW),
        selected,
    );
    root.spawn((Button, PauseButton::Row(RowId::Package(i)), node))
        .with_children(|r| {
            sm_text(r, &f.entry, &label, 10.0, BASE, shade);
            sm_text(
                r,
                &f.entry,
                &value,
                lb.width - 10.0 - f.entry.font.width(&value),
                BASE,
                shade,
            );
        });
}

pub(super) fn draw_prompt(root: &mut ChildSpawnerCommands, f: &Faces, lb: ListBox, panel: &Panel) {
    if let Some(modal) = &panel.modal {
        draw_modal(root, f, lb, modal);
    }
}

fn draw_modal(root: &mut ChildSpawnerCommands, f: &Faces, lb: ListBox, modal: &Modal) {
    let (title, value, verb, confirm) = match modal {
        Modal::Permission {
            id,
            permissions,
            confirm,
        } => (
            fnv_util::words::trf("Allow permissions for {mod}?", &[("mod", id)]),
            if permissions.is_empty() {
                tr("None").to_owned()
            } else {
                permissions.clone()
            },
            tr("Enable code mod"),
            *confirm,
        ),
        Modal::NetworkApproval {
            id,
            hosts,
            confirm,
            ..
        } => (
            fnv_util::words::trf("Allow permissions for {mod}?", &[("mod", id)]),
            format!("Network hosts: {hosts}"),
            tr("Save"),
            *confirm,
        ),
        Modal::Edit {
            key,
            value,
            confirm,
            ..
        } => (key.clone(), format!("{value}|"), tr("Save"), *confirm),
    };
    let width = lb.width.min(640.0);
    let left = lb.left + (lb.width - width) / 2.0;
    let height = 260.0;
    let top = (page_h() - height) / 2.0;
    let (border, _) = highlight_colors();
    root.spawn((
        crate::interface::over_spread_view(full(), crate::interface::MIDDLE, true),
        BackgroundColor(Color::BLACK.with_alpha(0.6)),
        Button,
        GlobalZIndex(112),
    ));
    root.spawn((
        Node {
            border: UiRect::all(u(LINE)),
            ..from_middle(left, top, width, height)
        },
        BorderColor::all(border),
        BackgroundColor(Color::BLACK),
        GlobalZIndex(113),
    ))
    .with_children(|b| {
        let title = fit_text(|t| f.entry.font.width(t), &title, width - 32.0);
        sm_text(b, &f.entry, &title, 16.0, 40.0, color(Shade::Bright));
        for (i, line) in note_wrapped(&f.small.font, &value, width - 32.0)
            .into_iter()
            .take(5)
            .enumerate()
        {
            crate::interface::set_line(
                b,
                &f.small,
                &line,
                16.0,
                78.0 + NOTE_STEP * i as f32,
                color(Shade::Bright),
            );
        }
        let bw = (width - 48.0) / 2.0;
        for (text, answer, x) in [(verb, true, 16.0), (tr("Cancel"), false, width - bw - 16.0)] {
            b.spawn((
                Button,
                PauseButton::CodeModsAnswer(answer),
                boxed(at(x, height - ITEM - 12.0, bw, ITEM), confirm == answer),
            ))
            .with_children(|r| {
                sm_text(
                    r,
                    &f.entry,
                    &fit_text(|t| f.entry.font.width(t), text, bw - 20.0),
                    10.0,
                    BASE,
                    color(Shade::Bright),
                )
            });
        }
    });
}

#[cfg(feature = "test-support")]
pub mod codemod_test_support {
    use super::*;

    use bevy::ecs::system::RunSystemOnce;
    fn click(world: &mut World, button: PauseButton) {
        world
            .run_system_once(
                move |mut view: ResMut<PauseView>, launch: Res<Launch>, mut commands: Commands| {
                    let keys = ButtonInput::default();
                    let pressed = Pressed {
                        keys: &keys,
                        extra: Vec::new(),
                    };
                    match button {
                        PauseButton::Row(RowId::Package(i)) => view.code_mods.activate_row(&launch, i, &mut commands),
                        _ => view.code_mods.modal_input(&pressed, Some(button), &[], &mut commands),
                    }
                },
            )
            .unwrap();
    }

    pub fn package(world: &mut World, i: usize) {
        click(world, PauseButton::Row(RowId::Package(i)));
    }

    pub fn answer(world: &mut World, yes: bool) {
        click(world, PauseButton::CodeModsAnswer(yes));
    }

    pub fn check_permission(world: &World) {
        assert!(matches!(&world.resource::<PauseView>().code_mods.modal,
            Some(Modal::Permission { id, permissions, confirm: false }) if id == "new-mod" && permissions == "ui"));
    }

    pub fn check_tab(mut app: App) {
        use crate::settings::{Setting, Settings, add_setting};
        use crate::settings_view::{Folding, Found, Visibility, project};

        let mut layout = SettingsLayout::default();
        let stock = settings_rail(layout.refresh(&[]), true, SettingsScope::default());
        assert!(!stock.contains(&RailItem::Tab(TAB)));
        assert!(stock.contains(&RailItem::Defaults));

        add_setting(
            &mut app,
            Setting {
                key: "codemod-asset-budget",
                group: TAB,
                label: "Preset",
                note: "",
                switches: "",
                get: |_| false,
                set: |_, _| {},
                slider: None,
            },
        );
        let world = app.world();
        let list = world.resource::<Settings>().list();
        let layout = layout.refresh(list);
        let rail = settings_rail(layout, true, SCOPE);
        assert_eq!(rail.iter().filter(|r| **r == RailItem::Tab(TAB)).count(), 1);
        assert!(!rail.contains(&RailItem::Defaults));
        assert_eq!(layout.placement_of(0).unwrap().heading, Some("Asset budget"));
        let entries = project(
            layout,
            list,
            SCOPE,
            &Visibility::of_world(world),
            &Found::default(),
            &Folding::default(),
        );
        let rows: Vec<_> = entries
            .iter()
            .filter_map(|entry| match entry {
                ViewEntry::Row(row) => Some(*row),
                _ => None,
            })
            .collect();
        assert_eq!(rows, [RowId::Setting(0), RowId::Package(0)]);
    }
}
