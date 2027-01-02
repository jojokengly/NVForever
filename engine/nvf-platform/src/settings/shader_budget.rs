//! Player-owned registration limits [design, #7469]. An absent mod host stays absent.
use bevy::prelude::*;
use nvf_play::settings::{add_choice_list, ChoiceList, Setting};
use nvf_codemods::codemod_p2a::fnv_codemod::phase3c::{ShaderBudget, ShaderLimit};
use nvf_codemods::codemod_p3c::Phase3cBridge;

#[derive(Resource, Default)]
struct PlayerBudget(ShaderBudget);

pub fn register(app: &mut App) {
    app.init_resource::<PlayerBudget>();
    macro_rules! row {
        ($kind:ident, $key:literal, $label:literal, $note:literal) => {{
            const LIMIT: ShaderLimit = ShaderLimit::$kind;
            fn chosen(w: &World) -> String {
                w.resource::<PlayerBudget>().0.value(LIMIT).to_string()
            }
            fn pick(w: &mut World, text: &str) -> bool {
                let Ok(value) = text.trim().parse::<usize>() else {
                    return false;
                };
                let mut budget = w.resource::<PlayerBudget>().0;
                if !budget.set(LIMIT, value) {
                    return false;
                }
                w.resource_mut::<PlayerBudget>().0 = budget;
                if let Some(bridge) = w.get_resource::<Phase3cBridge>() {
                    bridge.set_shader_budget(budget);
                }
                true
            }
            add_choice_list(
                app,
                Setting {
                    key: $key,
                    group: "Code Mods",
                    label: $label,
                    note: $note,
                    switches: "",
                    get: |_| false,
                    set: |_, _| {},
                    slider: None,
                },
                ChoiceList {
                    names: |_| LIMIT.choices().into_iter().map(|n| n.to_string()).collect(),
                    chosen,
                    pick,
                    save: chosen,
                    load: pick,
                    ask_keep: false,
                },
            );
        }};
    }
    row!(Trips, "codemod-shader-max-loops", "Loop iterations", "Maximum iterations of a proven bounded loop. Unbounded loops remain unavailable. Applies to new shaders. Higher limits can lower frame rates.");
    row!(Textures, "codemod-shader-max-textures", "Texture operations", "Maximum texture operations per fragment, including calls and repeated samples. Applies to new shaders. Higher limits can lower frame rates.");
    row!(Statements, "codemod-shader-max-statements", "Dynamic statements", "Maximum statements per fragment, including repeated work in loops and calls. Applies to new shaders. Higher limits can lower frame rates.");
    row!(Expressions, "codemod-shader-max-expressions", "Dynamic expressions", "Maximum expressions per fragment, including repeated work in loops and calls. Applies to new shaders. Higher limits can lower frame rates.");
}
