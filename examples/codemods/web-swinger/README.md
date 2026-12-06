# Web-Swinger & Parkour (Code Mods 0.2 Zero-ESP Example)

A self-contained **Zero-ESP** NVForever Code Mod (`api = "0.2"`, `runtime = "luau"`) demonstrating Spider-Man pendulum web-swinging, ledge-mantle parkour, and Sandevistan slow-motion with zero `.esp`/`.esm` files.

## What It Demonstrates

- **`physics-movement` (`physics.write`):** Real-time pendulum tether (`physics.attach_tether` / `physics.detach_tether`), air-control layer (`physics.set_air_control`), launch impulses (`physics.add_impulse`), 4-stage ledge detection (`physics.find_ledge`), and layered Sandevistan time dilation (`physics.set_time_scale`).
- **`spatial-query` (`game.read`):** Live gameplay-tier `spatial.raycast` to latch webs onto Goodsprings structures and terrain.
- **`input-camera` (`input.bind`):** Dynamic namespaced actions (`web_swing`, `mantle`, `sandevistan_slowmo`) via `input.register_action`, `events_v02.subscribe("input-action")`, and dynamic swing camera FOV boost + banking roll + trauma shake (`camera.set_layer` / `camera.clear_layer`).
- **`vfx-render` (`vfx.draw`) & `audio-3d` (`audio.play`):** Crisp 3D web cable (`vfx.set_rope`), Sandevistan post-process tint (`vfx.set_post_process_layer`), and package-confined procedural WAV `assets/audio/thwip.wav` (`audio.play_sound_3d`).
- **`hooks` (`fall-damage`):** Zeroes fall damage while actively swinging.
- **Clean Revert:** Disabling, unloading, or running `codemod reload web-swinger` in the console cleanly retires every tether, rope, camera layer, time-scale layer, and input binding.

## Checking & Running

```sh
cargo run -p fnvtool -- codemod check examples/codemods/web-swinger
nvforever --play --codemod examples/codemods/web-swinger
```

Trigger a live showcase swing from the in-game console (`~`):

```text
WebSwing_DemoSwing
```
