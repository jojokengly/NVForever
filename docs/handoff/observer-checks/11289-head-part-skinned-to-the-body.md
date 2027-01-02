# Does a head part skinned to the body draw on the skeleton, with its weights in the partition alone?

Priority: P3
Needs: a made-up mesh put at a hair model's path (no mod's file), screenshots; unattended.
Spec: #11289; docs/spec-notes/nif.md §6 "Where the weights are", docs/spec-notes/actors.md §1.2

NVForever now: a hair, head or other head part with a skin is bound to the skeleton's bones by name whatever its `Prn` says; the weights are `NiSkinData`'s, or `NiSkinPartition`'s when that block has none [hypothesis: the original draws from the partition]. Skin-shader shapes of a hair model are not tinted by the hair colour [hypothesis].

In the original, a person whose hair model is replaced by a simple mesh skinned to the spine, arms and head, its root's `Prn` naming `Bip01 Head`:

1. Weights in both blocks: does the mesh stand upright and follow the arms and the spine?
2. Weights in the partition alone: the same picture, a rigid piece on the head, or nothing?
3. The mesh with the skin shader (type 14) and a dark hair colour on the person: is it tinted?
4. With a hat on: is the whole mesh hidden when it has no `Hat` shape?

Report a screenshot standing and one walking for each. With the Mariposa super mutant race itself: what the jumpsuit looks like on the player.
