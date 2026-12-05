# Quest Pilot collection stock

- [observed in NVForever] The [#5155 Camp Searchlight trace](https://github.com/LootJunkieAzza/NVForever/issues/5155)
  credited five dogtags to all ten acquisition steps. VMS43's collection
  counter stayed at five. The No, Not Much and Dead Money traces also credited
  the first collected unit again on the next step.
- [design] Campaign collection steps credit items gained during the chain once
  per unit. The inventory at chain start is already accounted for, and picking
  up items in combat before a collection step can supply unused credit.
  Pilot reduces that accounting when it observes a lower inventory count.
- [design] Partial collections reduce the current step's remaining count.
  World pickups and the existing scripted fallback request only the remainder.
- [design] At a collection errand's destination, Pilot credits items gained
  during the walk before requesting a transfer. If the transfer is short,
  the fallback grants only the units still missing.
- [design] Corpse and container transfers run item OnAdd before the runtime
  snapshots inventory. Each Irradiated NCR Dogtag runs OnAdd once so stacked
  pickups can advance VMS43.DogTagCollected for every tag. Other stacks use
  one OnAdd per transfer, matching the inventory observer's convention.
