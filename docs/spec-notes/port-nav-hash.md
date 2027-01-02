# Navigation triangle index hasher

[design] Hash internal triangle indices (`u32`) in `NavGraph::behind` and `NavGraph::search` with a multiplicative integer hasher (`0x517c_c1b7_2722_0a95`, 32-bit xor-fold, matching `fnv-ui`'s `IndexHasher`) instead of default SipHash. Route costs, expansion order bounds and the exact A* heuristic weight (`1.0`) are unchanged.

Ported from [Forever-Sunset b530ca8c2](https://github.com/FadedLight/Forever-Sunset/commit/b530ca8c25a8b7bf5b8823c87659f0856b8672b6) (navigation hashing hunk only; `0485daf0ab` carries the same code). DCO-certified by FadedLight in #9368.
