# What do xNVSE's lock, terminal and repair events pass, and when do they run?

Priority: P3
Needs: xNVSE (with a console-print add-on, or the capture tools' `PrintToConsole` probes);
a save beside a locked door or container, a lockable terminal, a damaged weapon and a
repair vendor (Doc Mitchell's house will do for the first two); a person at the keyboard
for the lockpicking and hacking games
Spec: #9045, [ext-events.md](../../spec-notes/ext-events.md) §2.1, [lockpicking.md](../../spec-notes/lockpicking.md) §5

The event page gives these events no first argument and names only the second: the object
(`OnLockBroken`, `OnLockpickSuccess`, `OnLockpickBroken`), the terminal
(`OnTerminalHacked`, `OnTerminalHackFailed`), and for `OnRepair` the repaired inventory
item, then the repairer and the repair kind (0 normal, 1 vendor), "four arguments"
[documented: NVSE Event Handling].

## Lock observations

[observed: 2026-12-27, original FNV 1.4.0.525, xNVSE 6.4.9, isolated read-only
script probes, full plugin versions, load order and sequences in
[ext-showoff.md §15](../../spec-notes/ext-showoff.md#15-showoffonlockpickmenuclose)]
The lock reference was the first argument. Manual and forced opens both sent
`OnLockpickSuccess` after unlock (forced 3/3). `OnLockpickBroken` saw one pin
inside the handler and zero immediately afterwards (3/3). Failed forcing sent
`OnLockBroken` without a pin-break event, with GetLocked 2 at menu close.

One failed force starting with one pin still showed one after `OnLockBroken`.
Repeat before changing consumption. [design] Retain the existing pin loss covered
by the force unit test and the floor-safe smoke scenario.

## Still open

[hypothesis] Verify the following separately:

- filter positions, XP ordering, forced XP and statistics, lock state inside
  `OnLockBroken` and practice suppression of xNVSE lock events;
- the terminal and repair handlers take the named thing first (terminal alone,
  or item, repairer, kind);
- the terminal events run after the access and the XP are settled;
- `OnRepair` runs after the condition (and the vendor's caps) changed; its item is the
  extender's inventory reference to the item's kind in the player's inventory; for a
  vendor's repair the repairer is the vendor.

Register a handler for each event with SetEventHandler, taking four parameters
(`ref a, ref b, ref c, int d`) or as many as the event gives, that prints how many it got
and each value (`IsFormValid`, `GetBaseObject`, `GetLocked`, the item's condition, the
player's XP and bobby pins). Then pick a lock, break a pin, force a lock open, force one
until it breaks, hack a terminal, lock one out, repair a weapon from the Pip-Boy and one at
a vendor. Report, for each: which events ran and how often, each parameter's value, and the
state the handler read (unlocked yet, pin gone yet, XP given yet, condition changed yet).
