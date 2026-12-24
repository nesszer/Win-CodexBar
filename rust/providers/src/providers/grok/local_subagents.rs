//! Reconciles linked Grok subagent turns with their parent session (#5605, #5670).
//!
//! Grok persists session deltas, including child tokens. A linked child turn
//! folded into the next parent turn is dropped so the same tokens are never
//! counted twice. Parents are visited before children so a nested subagent is
//! counted once and a priced ancestor covers the cost of every turn folded into
//! it, even through an unpriced intermediate turn.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use chrono::{DateTime, Duration, Local};

use super::{MAX_FOLD_GAP_SECS, Scan, Session, Turn, Window};

type Charges = HashMap<usize, (DateTime<Local>, bool)>;

pub(super) fn reconcile_children(
    scan: &mut Scan<'_>,
    sessions: &mut BTreeMap<String, Session>,
    window: &Window,
) {
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, session) in sessions.iter() {
        let Some(parent) = session.parent.as_deref() else {
            continue;
        };
        if parent != id.as_str() && sessions.get(parent).is_some_and(|ledger| !ledger.signals) {
            children
                .entry(parent.to_string())
                .or_default()
                .push(id.clone());
        }
    }
    let child_ids: BTreeSet<&str> = children
        .values()
        .flat_map(|ids| ids.iter().map(String::as_str))
        .collect();
    let mut pending: Vec<String> = children
        .keys()
        .filter(|key| !child_ids.contains(key.as_str()))
        .cloned()
        .collect();
    let mut kept: BTreeMap<String, Vec<Turn>> = BTreeMap::new();
    let mut charges: BTreeMap<String, Charges> = BTreeMap::new();
    // Visit parents first. A nested turn can already be priced by a more distant ancestor.
    while let Some(parent) = pending.pop() {
        let Some(ids) = children.remove(&parent) else {
            continue;
        };
        let Some(ledger) = sessions.get(&parent) else {
            continue;
        };
        pending.extend(ids.iter().filter(|id| children.contains_key(*id)).cloned());
        let inherited = charges.remove(&parent);
        let mut candidates: VecDeque<(usize, Turn)> = {
            let mut list: Vec<(usize, Turn)> = ledger
                .turns
                .iter()
                .cloned()
                .enumerate()
                .filter(|(_, turn)| window.contains(turn.ended_at))
                .collect();
            list.sort_by_key(|(_, turn)| turn.ended_at);
            list.into()
        };
        let mut ordered: Vec<(String, usize, Turn)> = Vec::new();
        for id in &ids {
            let Some(session) = sessions.get(id) else {
                continue;
            };
            kept.insert(id.clone(), Vec::new());
            for (offset, turn) in session.turns.iter().enumerate() {
                if window.contains(turn.ended_at) {
                    ordered.push((id.clone(), offset, turn.clone()));
                }
            }
        }
        ordered.sort_by_key(|(_, _, turn)| turn.ended_at);
        // Check possible later folds once, then allocate each parent's tokens in completion order.
        if !scan.partial {
            let mut remaining: Vec<&Turn> = candidates.iter().map(|(_, turn)| turn).collect();
            let mut largest: HashMap<&str, u64> = HashMap::new();
            for (_, _, child) in ordered.iter().rev() {
                if child.tokens == 0 {
                    continue;
                }
                while let Some(turn) = remaining.last() {
                    if turn.ended_at < child.ended_at {
                        break;
                    }
                    let turn = remaining.pop().expect("checked last");
                    for model in &turn.models {
                        let largest = largest.entry(model.as_str()).or_default();
                        *largest = (*largest).max(turn.tokens);
                    }
                }
                if !child.models.is_empty()
                    && child.models.iter().all(|model| {
                        largest.get(model.as_str()).copied().unwrap_or(0) >= child.tokens
                    })
                {
                    scan.partial = true;
                    break;
                }
            }
        }
        let mut consumed = 0u64;
        for (id, offset, child) in ordered {
            while let Some((_, turn)) = candidates.front() {
                if turn.ended_at < child.ended_at {
                    candidates.pop_front();
                    consumed = 0;
                } else {
                    break;
                }
            }
            let folded = candidates.front().and_then(|(slot, turn)| {
                let within_gap =
                    turn.ended_at - child.ended_at <= Duration::seconds(MAX_FOLD_GAP_SECS);
                (!child.models.is_empty()
                    && within_gap
                    && child.tokens <= turn.tokens.saturating_sub(consumed)
                    && child.models.iter().all(|model| turn.models.contains(model)))
                .then_some((*slot, turn.ended_at, turn.cost_usd.is_some()))
            });
            if let Some((slot, turn_date, turn_priced)) = folded {
                consumed = consumed.saturating_add(child.tokens);
                let (date, priced) = inherited
                    .as_ref()
                    .and_then(|map| map.get(&slot).copied())
                    .unwrap_or((turn_date, turn_priced));
                if children.contains_key(&id) {
                    charges
                        .entry(id.clone())
                        .or_default()
                        .insert(offset, (date, priced || child.cost_usd.is_some()));
                }
                // The parent's aggregate contains the tokens but may lack a price for its own work.
                if !priced
                    && let Some(cost) = child.cost_usd
                    && let Some(turns) = kept.get_mut(&id)
                {
                    turns.push(Turn {
                        ended_at: date,
                        tokens: 0,
                        models: child.models.clone(),
                        partial: false,
                        cost_usd: Some(cost),
                    });
                }
                continue;
            }
            if let Some(turns) = kept.get_mut(&id) {
                turns.push(child);
            }
        }
    }
    if !children.is_empty() {
        scan.partial = true;
    }
    for (id, turns) in kept {
        if let Some(session) = sessions.get_mut(&id) {
            session.turns = turns;
        }
    }
}
