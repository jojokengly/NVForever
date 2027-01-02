# Pinned tumbleweed gust end and spin settle

[design] End a wind-driven body's gust early if, after the first `0.5` s (`PINNED_SECS`), its maximum horizontal speed stays below `30.0` game units/s (`PINNED_SPEED`) for `0.5` s (`PINNED_SECS`). Once the gust is over and horizontal speed is below `PINNED_SPEED`, damp awake wind-blown bodies' angular velocity by `4.0` rad/s² (`SPIN_SETTLE`) via `PhysWorld::slow_spin` alongside linear settling (`SETTLE`). The `wind summary` exit log counts early-ended gusts.

Ported from [Forever-Sunset 3d9a82337](https://github.com/FadedLight/Forever-Sunset/commit/3d9a82337ea51e44ffa2c3dd7fb3e66d85292a96) (unchanged in `0485daf0ab`). DCO certified by FadedLight in #9368.
