# JIP LN `DropAlt` and `DropMeAlt`

Plain-language notes for `DropAlt` (`crates/fnv-extender/src/nvse_gaps.rs`) and
`DropMeAlt` (`crates/fnv-extender/src/nvse_jip3.rs`). No JIP LN DLL or implementation
source was consulted.

## 1. Quantity

- `actor.DropAlt itemOrList [quantity] [clearOwnership]` and
  `invRef.DropMeAlt [quantity] [clearOwnership]` drop up to `quantity` units of the
  item; omitting `quantity` or passing `0` or a negative value drops the entire stack
  [documented: GECK wiki `DropAlt`, `DropMeAlt`; positive quantity drop on `DropAlt`
  also observed: `gaps3`].

## 2. FormList expansion and repeated entries (`DropAlt`)

- `DropAlt` accepts either a single item base form or a `FLST` (`FormList`) and drops
  up to `quantity` of each member in the list [documented: GECK wiki `DropAlt`].
- Expanding `FLST` members in list order via `list_members`, skipping absent/unowned
  members without error or `OnDrop` dispatch, and processing repeated entries in a
  `FLST` once per occurrence (each entry dropping up to `quantity` from whatever
  remains in inventory) are [design] (unprobed in live FNV).
- Standalone temporary `FLST` forms created outside `FormStore` are not yet expanded
  [not built].

## 3. Ownership (`clearOwnership`)

- Passing a non-zero `clearOwnership` clears ownership on each newly dropped world
  reference (`extra.owner = None` and removing any `showoff.temp_owners` entry);
  omitting it or passing `0` preserves the stack's ownership [documented: GECK wiki
  `DropAlt`, `DropMeAlt`].
- Clearing ownership on each created reference before `note_created` and before
  `OnDrop` dispatch (so `OnDrop` handlers observe the cleared owner) is [design]
  (unprobed in live FNV).

## 4. `OnDrop` script event

- Both `DropAlt` and `DropMeAlt` trigger the `OnDrop` script event where applicable
  [documented: GECK wiki `DropAlt`, `DropMeAlt`]. NVForever invokes both the
  extender's `SetEventHandler "OnDrop"` (`(dropper, droppedRef)`) and the item base
  form's own `Begin OnDrop` script block (`Game::item_event` with `event::ON_DROP`,
  subject `dropper`).
- Dispatching `SetEventHandler "OnDrop"` followed by the item's `Begin OnDrop` block
  once per created world reference (after `clearOwnership` and `note_created`) is
  [design] (unprobed in live FNV).

## 5. Remaining limitations

- Mixed-stack `Pick::ANY` selection (dropping by base form rather than a specific
  inventory-reference `Extra` stack) and standalone temporary `FLST` forms in
  `DropAlt` remain [not built].
