//! Host arbitration for NPC barter (#6396). The other player's inventory is never
//! installed on PLAYER. Only its offered rows participate in the host's quote.
use super::*;
use crate::script::ScriptState;
use crate::sim::SimState;
use fnv_extender::traits::*;
use fnv_sim::{inventory::Extra, Inventory};
use nvf_coop::repl::ItemData;
use nvf_coop::vendor::{self as wire, BarterTerms, Body, Line, Vendor};
use std::sync::atomic::{AtomicU32, Ordering};

pub(crate) fn next_id() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug)]
pub(super) struct Counter {
    pub side: Side,
    pub items: Inventory,
    pub caps: i32,
    id: u32,
    ready: bool,
    pending: Option<(Vendor, Reservation)>,
    /// The host's barter settings, from a host that sends them (feature 10692).
    terms: Option<BarterTerms>,
}

/// Kept outside the spendable inventory until the matching receipt. Return
/// only these groups, preserving any unrelated script changes in the meantime.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reservation(Inventory);

impl Reservation {
    pub(crate) fn hold(&mut self, item: FormId, extra: Extra, n: i32) {
        self.0.add_extra(item, n, extra);
    }

    pub(crate) fn pay(&mut self, pocket: &mut Inventory, caps: FormId, cost: i32) -> bool {
        if pocket.free_count(caps) < cost { return false; }
        for (e, n) in pocket.take(caps, cost) {
            self.hold(caps, e, n);
        }
        true
    }

    pub(crate) fn commit(&mut self, player: &mut Inventory, pocket: Inventory) {
        let tokens: Vec<_> = self.0.iter().filter_map(|(item, _)| {
            player.token(item).map(|token| (item, token))
        }).collect();
        for (item, (value, form)) in tokens {
            self.0.set_token(item, value, form);
        }
        *player = pocket;
    }

    pub(crate) fn release(self, player: &mut Inventory) {
        self.return_groups(player, None);
    }

    fn return_groups(self, player: &mut Inventory, repair: Option<f32>) {
        for (item, mut extra, n) in self.0.groups() {
            if let Some(to) = repair { extra.condition = (to < 1.0).then_some(to); }
            player.add_extra(item, n, extra);
            if let Some((value, form)) = self.0.token(item) {
                player.set_token(item, value, form);
            }
        }
    }

    pub(crate) fn repaired(mut self, player: &mut Inventory, caps: FormId, to: f32) {
        self.0.remove(caps, self.0.count(caps));
        self.return_groups(player, Some(to));
    }
}

/// Wire `Line` (`ItemData`) carries no `equipment_id`, so identified units cannot be serialized.
fn line((base, at, mods, equipment_id): Units, count: i32) -> Option<Line> {
    if equipment_id.is_some() {
        return None;
    }
    Some(Line { base: base.0, count, data: ItemData { condition: at.map(f32::from_bits), mods, ..Default::default() } })
}

fn units(l: &Line) -> Units {
    (FormId(l.base), l.data.condition.map(f32::to_bits), l.data.mods, None)
}

fn add(inv: &mut Inventory, l: &Line) -> Option<()> {
    let (base, n, data) = (FormId(l.base), l.count.abs(), l.data);
    inv.count(base).checked_add(n)?;
    inv.add_extra(base, n, Extra {
        condition: data.condition.filter(|c| *c < 1.0), mods: data.mods,
        magazine: data.magazine.map(u32::from), owner: data.owner.map(FormId), ..Default::default()
    });
    Some(())
}

impl Counter {
    pub(super) fn ask(&mut self, t: &Trade, player: &mut Inventory) -> String {
        if self.side != Side::Container || !self.ready {
            return "Waiting for the vendor's stock".into();
        }
        if t.offered.iter().any(|side| side.keys().any(|u| u.3.is_some())) {
            return "Identified items cannot be traded with a shared vendor".into();
        }
        let Ok(paid) = i32::try_from(t.paid()) else { return "Trade too large".into() };
        let Some(mut lines) = t.offered[0].iter().map(|(&u, &n)| line(u, n)).collect::<Option<Vec<_>>>() else {
            return "Identified items cannot be traded with a shared vendor".into();
        };
        let mut pocket = player.clone();
        let mut held = Reservation::default();
        if paid == i32::MIN || (paid < 0 && !held.pay(&mut pocket, t.caps, -paid)) {
            return "Not enough caps".into();
        }
        for (&u, &n) in &t.offered[1] {
            if pocket.count_at(u.0, units_pick(&u)) < n { return "The item is gone".into(); }
            for (e, count) in pocket.take_at(u.0, n, units_pick(&u)) {
                if e.equipment_id.is_some() {
                    return "Identified items cannot be traded with a shared vendor".into();
                }
                held.hold(u.0, e, count);
                let Some(mut l) = line(u, -count) else {
                    return "Identified items cannot be traded with a shared vendor".into();
                };
                let Ok(magazine) = e.magazine.map(u16::try_from).transpose() else { return "Unsupported magazine".into() };
                l.data.magazine = magazine;
                l.data.owner = e.owner.map(|o| o.0);
                lines.push(l);
            }
        }
        // Refuse an unrepresentable payout or delivery before the host commits.
        let mut room = BTreeMap::new();
        for (&(item, _, _, _), &count) in &t.offered[0] {
            let total = room.entry(item).or_insert_with(|| pocket.count(item));
            let Some(next) = total.checked_add(count) else { return "Trade too large".into() };
            *total = next;
        }
        if paid > 0 && pocket.count(t.caps).checked_add(paid).is_none() { return "Trade too large".into(); }
        let body = Body::Trade { skill: t.skill, discount: t.discount, paid, lines };
        let request = Vendor { merchant: t.merchant.0, id: next_id(), body };
        if wire::unpack(&wire::pack(&request)).as_ref() != Some(&request) { return "Trade too large or unsupported".into(); }
        held.commit(player, pocket);
        self.pending = Some((request, held));
        "Waiting for the host".into()
    }
}

impl MenuModel {
    pub(crate) fn wait_for_vendor(&mut self) {
        self.counter = Some(Counter { side: Side::Container, items: Inventory::new(), caps: 0, id: next_id(), ready: false, pending: None, terms: None });
        self.set_vendor_prices(&[]);
        self.status = Some("Waiting for the vendor's stock".into());
    }

    /// Price both sides of a shared vendor by the host's script-set `prices`
    /// ([`script_prices`]) and, for any other item, its record. The list shows them at its
    /// next refresh.
    pub fn set_vendor_prices(&mut self, prices: &[(u32, i32)]) {
        self.vendor_prices = Some(prices.iter().map(|&(item, price)| (FormId(item), price)).collect());
    }

    /// The shop and the pending order belong to the previous host's world.
    pub fn restart_vendor(&mut self, world: &mut World<'_>) {
        if self.vendor_watch().is_some() {
            self.cancel_vendor(world);
            self.clear_offer();
            self.quantity = None;
            self.wait_for_vendor();
        }
    }

    pub(crate) fn cancel_vendor(&mut self, world: &mut World<'_>) {
        if let Some((_, held)) = self.counter.as_mut().and_then(|c| c.pending.take()) {
            if let Ok(player) = world.inventory_mut(PLAYER) { held.release(player); }
        }
    }

    pub fn vendor_watch(&self) -> Option<(u32, u32)> {
        let c = self.counter.as_ref().filter(|c| c.side == Side::Container)?;
        Some((self.trade.as_ref()?.merchant.0, c.id))
    }

    pub fn vendor_request(&self) -> Option<&Vendor> {
        self.counter.as_ref()?.pending.as_ref().map(|(request, _)| request)
    }

    /// The host's barter settings, while its stock is on this guest's screen.
    pub fn vendor_terms(&self) -> Option<BarterTerms> {
        self.counter.as_ref()?.terms
    }

    /// The settings this barter prices its rows and allows sales by: the host's on a
    /// guest's screen, else (or with an older host) this game's own.
    pub fn barter_terms(&self) -> BarterTerms {
        self.vendor_terms().unwrap_or_else(|| BarterTerms {
            kinds: self.barter_kind_mults.map(Into::into),
            free_price: self.free_item_price,
            script_mults: self.trade.as_ref().map_or([None; 2], |t| t.mult_set),
            keeps_to_list: self.vendor_lists_both,
            no_selling: self.no_selling,
        })
    }

    pub fn vendor_stock(&self) -> (i32, Vec<Line>) {
        let caps = self.trade.as_ref().map_or(0, |t| t.purse[0]);
        (caps, self.list(Side::Container).rows.iter().filter_map(|r| line(r.units(), r.count)).collect())
    }

    /// Replace the screen's remote column only. A script refresh or a category change
    /// must not put the local vendor's inventory back on screen.
    pub fn show_vendor(&mut self, caps: i32, lines: &[Line], terms: Option<BarterTerms>) {
        let Some(c) = self.counter.as_mut() else { return };
        let mut items = Inventory::new();
        for l in lines {
            let item = FormId(l.base);
            if l.count < 1 || items.count(item).checked_add(l.count).is_none() { return; }
            items.add_extra(item, l.count, Extra { condition: l.data.condition, mods: l.data.mods, ..Default::default() });
        }
        if !c.ready { self.status = None; }
        c.ready = true;
        c.caps = caps;
        c.items = items;
        c.terms = terms;
        if let (Some(terms), Some(t)) = (terms, self.trade.as_mut()) { t.mult_set = terms.script_mults; }
        self.quantity = None;
        // Never silently accept a smaller basket after a competing purchase.
        if c.pending.is_none() && self.trade.as_ref().is_some_and(|t| !t.is_empty()) {
            self.invalidate_vendor_offer();
        }
    }

    pub fn invalidate_vendor_offer(&mut self) {
        self.quantity = None;
        self.clear_offer();
        self.status = Some("Stock changed. Review the trade.".into());
    }

    fn clear_offer(&mut self) {
        if let Some(t) = &mut self.trade { t.offered = Default::default(); }
    }

    /// Only the matching grant can pay or deliver. A repeated answer finds no request.
    pub fn vendor_answer(&mut self, world: &mut World<'_>, answer: &Vendor) -> Option<Applied> {
        let request = self.vendor_request()?;
        if (request.merchant, request.id) != (answer.merchant, answer.id) { return None; }
        if !matches!(answer.body, Body::Granted(_) | Body::Refused) { return None; }
        let (stock, merchant, caps) = self.trade.as_ref().map(|t| (t.stock, t.merchant, t.caps))?;
        let player = world.inventory_mut(PLAYER).ok()?;
        let Body::Trade { lines, paid, .. } = &request.body else { return None };
        let mut out = Applied::default();
        match &answer.body {
            Body::Granted(goods) => {
                // The host splits purchases by source. Sales can split by owner
                // or magazine. Compare menu rows, keeping the two directions apart.
                let mut purchases = BTreeMap::new();
                let mut sales = BTreeMap::new();
                for l in lines {
                    let rows = if l.count < 0 { &mut sales } else { &mut purchases };
                    *rows.entry(units(l)).or_insert(0i32) += l.count.abs();
                }
                let mut delivered = BTreeMap::new();
                for l in goods {
                    *delivered.entry(units(l)).or_insert(0i32) += l.count;
                }
                if delivered != purchases {
                    self.cancel_vendor(world);
                    self.clear_offer();
                    self.status = Some("The delivery did not match the order.".into());
                    return None;
                }
                // The selected groups are already held. Aggregate only the events.
                for ((item, _, _, _), count) in sales {
                    out.sold.push(Sale { item, seller: PLAYER, buyer: stock, count });
                }
                for ((item, _, _, _), count) in purchases {
                    out.sold.push(Sale { item, seller: merchant, buyer: PLAYER, count });
                }
                // If a script filled a destination stack since acceptance, keep
                // the hold and request for the cached grant instead of refunding
                // a trade the host already committed.
                let mut after = player.clone();
                if *paid > 0 {
                    after.count(caps).checked_add(*paid)?;
                    after.add(caps, *paid);
                }
                for l in goods { add(&mut after, l)?; }
                *player = after;
                world.prune_equip_locks(PLAYER);
                out.traded = paid.unsigned_abs();
                out.changed = true;
                self.counter.as_mut()?.pending = None;
                self.moved_items = true;
                self.status = Some("Traded".into());
            }
            Body::Refused => {
                self.cancel_vendor(world);
                self.status = Some("Trade refused. Review the vendor's stock.".into());
            }
            _ => return None,
        }
        self.clear_offer();
        Some(out)
    }

    /// Verify the exact basket against a fresh, unfiltered menu. The normal price
    /// calculation has to retain every requested unit and agree on the actual payment.
    pub(super) fn settle_vendor<'w>(&mut self, world: &mut World<'w>, request: &Vendor, quote: Option<&mut BarterQuote<'_, 'w>>) -> Option<(Vec<Line>, Vec<FormId>)> {
        let Body::Trade { skill, discount, paid, lines } = &request.body else { return None };
        if self.no_selling && lines.iter().any(|l| l.count < 0) { return None; }
        let t = self.trade.as_mut()?;
        if request.merchant != t.merchant.0 || t.stock == PLAYER || t.merchant == PLAYER { return None; }
        t.skill = *skill;
        t.discount = *discount;
        let mut sales = Inventory::new();
        let mut offered: [BTreeMap<Units, i32>; 2] = Default::default();
        let mut puts = 0;
        for l in lines {
            if l.base == t.caps.0 || fnv_game::ext_state::nvse_data::is_clone_alias(FormId(l.base)) { return None; }
            let sold = l.count < 0;
            if sold {
                puts += -l.count;
                if puts > nvf_coop::loot::PUT_MAX { return None; }
                add(&mut sales, l)?;
            }
            let n = offered[usize::from(sold)].entry(units(l)).or_default();
            *n += l.count.abs();
            if *n > nvf_coop::loot::COUNT_MAX { return None; }
        }
        t.offered = offered.clone();
        // Never this game's own prices, which the guest was not told.
        self.vendor_prices.get_or_insert_default();
        self.counter = Some(Counter { side: Side::Player, items: sales, caps: 0, id: 0, ready: false, pending: None, terms: None });
        self.refresh_trade(world, quote).ok()?;
        let t = self.trade.as_ref()?;
        if t.offered != offered || t.paid() != i64::from(*paid) || t.is_empty() { return None; }
        commit(world, t, lines, *paid)
    }
}

/// Stage only the affected vendor inventories. A missing item, a short purse or
/// an answer that cannot fit in one reliable item leaves the entire order untouched.
fn commit(world: &mut World<'_>, t: &Trade, lines: &[Line], paid: i32) -> Option<(Vec<Line>, Vec<FormId>)> {
    let mut stores = BTreeMap::new();
    for &holder in std::iter::once(&t.stock).chain(&t.also_from) {
        if holder == PLAYER { return None; }
        stores.insert(holder, world.inventory_mut(holder).ok()?.clone());
    }
    let mut goods = Vec::new();
    let mut loose = Vec::new();
    for (&u, &n) in &t.offered[0] {
        if u.3.is_some() { return None; }
        let mut left = n;
        for holder in std::iter::once(&t.stock).chain(&t.also_from) {
            if left == 0 { break; }
            if u.1.is_none() && world.forms.item(u.0).is_some_and(|i| matches!(i.kind, ItemKind::Weapon | ItemKind::Armor)) {
                break; // A loose gear row must not take an inventory unit of any condition.
            }
            let inv = stores.get_mut(holder)?;
            for (e, count) in inv.take_at(u.0, left, units_pick(&u)) {
                if e.equipped || e.equipment_id.is_some() { return None; }
                let mut l = line(u, count)?;
                l.data.owner = e.owner.map(|o| o.0);
                l.data.magazine = e.magazine.map(u16::try_from).transpose().ok()?;
                if !l.data.in_bounds() { return None; }
                goods.push(l);
                left -= count;
            }
        }
        if left > 0 && u.1.is_none() && u.2 == 0 && u.3.is_none() {
            for r in owned_loose(world, t.merchant) {
                let s = world.get(r).ok()?;
                if s.base != u.0 || s.extra.equipment_id.is_some() { continue; }
                let have = s.count.max(1);
                let take = have.min(left);
                loose.push((r, have - take));
                goods.push(line(u, take)?);
                left -= take;
                if left == 0 { break; }
            }
        }
        if left != 0 || goods.len() > wire::LINES { return None; }
    }
    let stock = stores.get_mut(&t.stock)?;
    for l in lines.iter().filter(|l| l.count < 0) { add(stock, l)?; }
    if paid < 0 {
        stock.count(t.caps).checked_add(-paid)?;
        stock.add(t.caps, -paid);
    } else if paid > 0 {
        let left = paid - stock.remove(t.caps, paid);
        if left > 0 {
            if t.merchant == t.stock { return None; }
            if let std::collections::btree_map::Entry::Vacant(entry) = stores.entry(t.merchant) {
                entry.insert(world.inventory_mut(t.merchant).ok()?.clone());
            }
            if stores.get_mut(&t.merchant)?.remove(t.caps, left) != left { return None; }
        }
    }
    // Each destination has just been resolved, with no scripts or other input between.
    for (holder, inv) in stores {
        *world.inventory_mut(holder).ok()? = inv;
        world.prune_equip_locks(holder);
    }
    for &(r, left) in &loose {
        if left == 0 { world.set_deleted(r, true).ok()?; } else { world.get(r).ok()?.count = left; }
    }
    Some((goods, loose.into_iter().map(|(r, _)| r).collect()))
}

/// Resolve stock and filters here on the host, never by a guest-supplied container ID.
/// The menu carries the host's barter tweaks: what an order is checked with is what
/// [`MenuModel::barter_terms`] tells the guest.
pub fn host_menu(script: &mut ScriptState, sim: &mut SimState, merchant: FormId, tweaks: Option<&crate::tweaks::TweakSettings>) -> Option<MenuModel> {
    let stock = super::super::merchant_stock(Some(script), sim, merchant);
    let rt = script.rt.as_mut()?;
    if stock == PLAYER || merchant == PLAYER { return None; }
    let (services, factions) = crate::script::with_world(rt, sim, |rt| {
        rt.game.guest_barter_vendor(merchant).then(|| (rt.game.services(merchant), rt.game.allow_sell_factions(merchant)))
    })?;
    let data: &'static fnv_game::GameData = rt.game.data;
    let mut m = MenuModel::barter_screen(&mut sim.world, merchant, stock, CAPS, 0.0, 0).ok()?;
    m.counter = Some(Counter { side: Side::Player, items: Inventory::new(), caps: 0, id: 0, ready: false, pending: None, terms: None });
    let t = m.trade.as_mut()?;
    t.sells = Some(Sells(std::sync::Arc::new(move |item| fnv_game::services::item_service(data, item).filter(|c| services & c == 0).map(fnv_game::services::name))));
    t.also_from = owned_stock(&sim.world, merchant, stock, &factions);
    t.hidden = rt.game.barter_hidden_for(merchant);
    t.mult_set = rt.game.barter_price_mults();
    t.value_vectors = rt.game.one111_vectors(fnv_extender::nvse_one111::vector::VALUE);
    if let Some(t) = tweaks {
        m.no_selling = t.no_selling;
        m.vendor_lists_both = t.game.vendor_lists_both;
        m.free_item_price = t.free_item_price;
        m.barter_kind_mults = t.barter_kind_mults();
    }
    m.refresh(&mut sim.world).ok()?;
    Some(m)
}

/// The prices scripts set in this game (`World::effective_worth`) that are not the record's,
/// for the guest's side of a shared vendor: every item's, as the guest may sell any. Left out
/// are temporary clones, which another game numbers its own way and no order may name. With
/// more than [`wire::PRICES_MAX`] there are none, and both sides go by the records.
pub fn script_prices(world: &World<'_>) -> Vec<(u32, i32)> {
    let prices: Vec<_> = world.item_overrides().filter(|(item, _)| !fnv_game::ext_state::nvse_data::is_clone_alias(*item)).filter_map(|(item, o)| {
        let price = o.value?.max(0);
        (world.forms.item(item)?.worth() != Some(price)).then_some((item.0, price))
    }).collect();
    if prices.len() > wire::PRICES_MAX {
        static TOLD: std::sync::Once = std::sync::Once::new();
        TOLD.call_once(|| bevy::log::warn!("barter: scripts set {} prices, too many to send: guests trade at the records' prices", prices.len()));
        return Vec::new();
    }
    prices
}

/// Settle a guest's order at `prices`, the script-set ones that guest was last sent.
pub fn host_trade(script: &mut ScriptState, sim: &mut SimState, v: &Vendor, prices: &[(u32, i32)], tweaks: Option<&crate::tweaks::TweakSettings>) -> Option<(Vec<Line>, Vec<FormId>)> {
    let mut m = host_menu(script, sim, FormId(v.merchant), tweaks)?;
    m.set_vendor_prices(prices);
    let rt = script.rt.as_mut()?;
    let mut quote = |world: &mut World<'static>, vendor, item, buying, caps: f32| {
        std::mem::swap(&mut rt.game.world, world);
        let price = rt.game.barter_quote(vendor, item, buying, f64::from(caps)) as f32;
        std::mem::swap(&mut rt.game.world, world);
        price
    };
    m.settle_vendor(&mut sim.world, v, Some(&mut quote))
}

/// Refresh an open screen after another player trades, retaining the script price hook.
pub fn refresh(m: &mut MenuModel, sim: &mut SimState, script: &mut ScriptState) {
    if let Some(rt) = script.rt.as_mut() {
        super::super::price_barter_with_hook(m, rt, sim);
        super::super::sync_ysi_model(m, &mut rt.game);
    }
}
