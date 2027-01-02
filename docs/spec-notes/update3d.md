# Reference model refresh

[documented: https://geckwiki.com/index.php/Update3D] Fallout New Vegas NVSE
Update3D takes a calling reference, no arguments and returns nothing. It updates
models and textures and reevaluates NPC inventory. The player is excluded by
default (AlternateUpdate3D defaults off, https://geckwiki.com/index.php/NVSE_Config_Options).
No original-game probe of this command is claimed. Update3DAlt return probes
do not establish Update3D behavior.

[design] Use the existing bounded queue shared with QueueRef3D, the settled
DeferRefUpdate3D requests and Update3DAlt's model flag on a reference that is no
actor. At the next frame each live owner may replace its
own model once, including when its path did not change. Re-read equipment from
simulation without changing inventory or selecting a new weapon. Native item
selection parity is unverified. Do not reset the player or revive unloaded
references. Reuse the normal world, resident, script-enabled and created
model builders. Reference overrides precede destruction and base model edits.
Keep the previous visual on failed preparation. Only successful replacements
expire file-backed mirror edits for that reference. Entity bindings and root
renames die with their entities (nif-held-node-lifetime.md and
nif-script-root-renames.md). Preserve cold writes awaiting first publication.
No renderer requests are saved. GPU and original-game parity remain untested.

[hypothesis] A base model edit (SetModelPath) counts for what is drawn or given
collision later: cells, the full-detail ring, distant objects and references a script
enables (`nvf_play::script_draw::EditedModels`). What is drawn already keeps its model
until it is asked for again. A load during play hands the edits to a new process (ext-save.md
§5), whose first place can be drawn before its scripts are ready: the streamer and the
collision get the paths from the handed-over edits at the start
(`destroyed::carry_base_models`).

[design] Collision built already stays as it was: Update3D and Update3DAlt draw the new
model only. A door's collision stays its record's model's, as its bodies follow that
model's sequences.
