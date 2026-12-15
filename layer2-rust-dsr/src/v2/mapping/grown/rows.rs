//! The grown mapping as rows (row version 2: the header carries the next
//! unit id, a unit row its id). Keys: `[0]` header; `[1, slot]` a live unit;
//! `[2, context unit, input unit]` a feed-forward row; `[3, unit]`
//! recurrence, `[4, unit]` gravity and `[5, unit]` affinity rows (unit ids
//! big-endian u32). An empty slot has no row; the header says how many slots
//! there are. Values use the saved-state codec's field encodings.
use super::super::codec::{Reader, Writer};
use super::super::math::{Centre, Code};
use super::super::rows::{
    code_bytes, floats_bytes, key, parse_key, same_bits, same_code, Delta, Row, RowShape, RowState,
    SetupPart, HEADER_KEY,
};
use super::super::MappingError;
use super::codec::{read_config, read_unit, write_config};
use super::links::{FeedRow, Links};
use super::units::{Unit, Units};
use super::{Core, Grown};
use std::collections::BTreeMap;

const HEADER_MAGIC: &[u8; 8] = b"mfnl2grH";
/// Version 7 persists per-row support counts on feed-forward rows; version 6
/// had weights only. Version 6: a unit is born only from at least 4 alike inputs (the
/// header's configuration holds `rho_birth` and `gather`). Version 5: repeats and copies of an input count once and nothing near
/// one recent input is published (`recent`); version 4 counted them apart,
/// so its centre may be one memory; version 3 counted any input that moved
/// a vector at all, so one of its units may be one input. Older rows are
/// refused.
const ROW_VERSION: u16 = 7;
pub(super) const UNIT: u8 = 1;
pub(super) const FEED_FORWARD: u8 = 2;
const TABLES: [u8; 3] = [3, 4, 5];

/// A header's state (no slots allocated yet), slot count and row count.
pub(super) struct Header {
    pub(super) grown: Core,
    pub(super) slots: usize,
    pub(super) declared: usize,
}

fn write_header(grown: &Core) -> Vec<u8> {
    let mut writer = Writer::new(HEADER_MAGIC, ROW_VERSION);
    write_config(&mut writer, &grown.config);
    for counter in [grown.seed, grown.events, grown.refused, grown.centre.count] {
        writer.u64(counter);
    }
    writer.floats(&grown.centre.mean);
    writer.u32(grown.units.next);
    writer.len(grown.units.slots.len());
    writer.len(grown.row_count());
    writer.finish()
}

pub(super) fn read_header(value: &[u8]) -> Result<Header, MappingError> {
    let mut reader = Reader::new(value, HEADER_MAGIC, ROW_VERSION)?;
    let config = read_config(&mut reader)?;
    let (seed, events, refused, count) =
        (reader.u64()?, reader.u64()?, reader.u64()?, reader.u64()?);
    let mean = reader.floats()?;
    let next = reader.u32()?;
    let (slots, declared) = (reader.len(0)?, reader.len(0)?);
    reader.finish()?;
    if mean.len() != config.dimensions || slots > config.max_units {
        return Err(MappingError::Corrupt("grown header shape"));
    }
    let grown = Core {
        config,
        seed,
        events,
        refused,
        centre: Centre { mean, count },
        units: Units {
            slots: Vec::new(),
            next,
        },
        links: Links::default(),
    };
    Ok(Header {
        grown,
        slots,
        declared,
    })
}

fn unit_value(unit: &Unit) -> Vec<u8> {
    let mut writer = Writer::plain();
    writer.u32(unit.id);
    writer.u64(unit.won);
    writer.u64(unit.last);
    writer.f32(unit.pulled);
    writer.floats(&unit.centre);
    writer.finish()
}

fn code_value(row: &Code) -> Vec<u8> {
    let mut writer = Writer::plain();
    writer.row(row);
    writer.finish()
}

fn feed_value(row: &FeedRow) -> Vec<u8> {
    let mut writer = Writer::plain();
    writer.row(&row.weights);
    writer.u32(row.support);
    writer.finish()
}

fn same_feed(a: &FeedRow, b: &FeedRow) -> bool {
    a.support == b.support && same_code(&a.weights, &b.weights)
}

fn feed_delta(
    new: &BTreeMap<(u32, u32), FeedRow>,
    old: &BTreeMap<(u32, u32), FeedRow>,
    delta: &mut Delta,
) {
    for (&(context, input), row) in new {
        if old
            .get(&(context, input))
            .is_none_or(|before| !same_feed(before, row))
        {
            delta
                .put
                .push((key(FEED_FORWARD, &[context, input]), feed_value(row)));
        }
    }
    let gone = old.keys().filter(|id| !new.contains_key(id));
    delta
        .delete
        .extend(gone.map(|&(context, input)| key(FEED_FORWARD, &[context, input])));
}

fn same_unit(a: &Unit, b: &Unit) -> bool {
    a.id == b.id
        && a.won == b.won
        && a.last == b.last
        && a.pulled.to_bits() == b.pulled.to_bits()
        && same_bits(&a.centre, &b.centre)
}

fn slot(index: usize) -> u32 {
    u32::try_from(index).expect("unit slots are bounded far below u32::MAX")
}

/// Puts for the keys of `new` whose rows differ from `old`'s, deletes for
/// the keys only `old` has; both in key order.
fn map_delta<K: Ord + Copy>(
    new: &BTreeMap<K, Code>,
    old: &BTreeMap<K, Code>,
    key_of: impl Fn(K) -> Vec<u8>,
    delta: &mut Delta,
) {
    for (&id, row) in new {
        if old.get(&id).is_none_or(|before| !same_code(before, row)) {
            delta.put.push((key_of(id), code_value(row)));
        }
    }
    let gone = old.keys().filter(|id| !new.contains_key(id));
    delta.delete.extend(gone.map(|&id| key_of(id)));
}

impl Core {
    fn table(&self, kind: u8) -> &BTreeMap<u32, Code> {
        match kind {
            3 => &self.links.recurrence,
            4 => &self.links.gravity,
            _ => &self.links.affinity,
        }
    }

    fn table_mut(&mut self, kind: u8) -> &mut BTreeMap<u32, Code> {
        match kind {
            3 => &mut self.links.recurrence,
            4 => &mut self.links.gravity,
            _ => &mut self.links.affinity,
        }
    }

    fn unit_delta(&self, before: &Self, delta: &mut Delta) {
        let (new, old) = (&self.units.slots, &before.units.slots);
        for index in 0..new.len().max(old.len()) {
            let id = slot(index);
            match (new.get(index).and_then(Option::as_ref), old.get(index)) {
                (Some(unit), Some(Some(was))) if same_unit(unit, was) => {}
                (Some(unit), _) => delta.put.push((key(UNIT, &[id]), unit_value(unit))),
                (None, Some(Some(_))) => delta.delete.push(key(UNIT, &[id])),
                (None, _) => {}
            }
        }
    }
}

impl Core {
    fn install_header(&mut self, value: &[u8]) -> Result<(), MappingError> {
        let Header {
            grown: header,
            slots,
            ..
        } = read_header(value)?;
        if !self.same_setup(&header) {
            return Err(MappingError::SetupMismatch);
        }
        if self.units.slots.iter().skip(slots).any(Option::is_some) {
            return Err(MappingError::Corrupt("header drops a live unit"));
        }
        self.units.slots.resize(slots, None);
        self.units.next = header.units.next;
        self.events = header.events;
        self.refused = header.refused;
        self.centre = header.centre;
        Ok(())
    }

    fn install_unit(&mut self, id: u32, value: &[u8]) -> Result<(), MappingError> {
        let mut reader = Reader::plain(value);
        let unit = read_unit(&mut reader, &self.config)?;
        reader.finish()?;
        let target = self.units.slots.get_mut(id as usize);
        let target = target.ok_or(MappingError::Corrupt("unit beyond the slots"))?;
        *target = Some(unit);
        Ok(())
    }

    pub(super) fn read_code(&self, value: &[u8]) -> Result<Code, MappingError> {
        let mut reader = Reader::plain(value);
        let row = reader.row(slot(self.units.slots.len()))?;
        reader.finish()?;
        Ok(row)
    }

    pub(super) fn read_feed(&self, value: &[u8]) -> Result<FeedRow, MappingError> {
        let mut reader = Reader::plain(value);
        let weights = reader.row(slot(self.units.slots.len()))?;
        let support = reader.u32()?;
        reader.finish()?;
        Ok(FeedRow { weights, support })
    }
}

impl Core {
    fn all_rows(&self) -> Vec<Row> {
        let mut rows = vec![(HEADER_KEY.to_vec(), write_header(self))];
        for (index, unit) in self.units.slots.iter().enumerate() {
            if let Some(unit) = unit {
                rows.push((key(UNIT, &[slot(index)]), unit_value(unit)));
            }
        }
        for (&(context, input), row) in &self.links.feed_forward {
            rows.push((key(FEED_FORWARD, &[context, input]), feed_value(row)));
        }
        for kind in TABLES {
            for (&unit, row) in self.table(kind) {
                rows.push((key(kind, &[unit]), code_value(row)));
            }
        }
        rows
    }

    fn changed_rows(&self, before: &Self) -> Delta {
        let mut delta = Delta {
            put: vec![(HEADER_KEY.to_vec(), write_header(self))],
            delete: Vec::new(),
        };
        self.unit_delta(before, &mut delta);
        feed_delta(
            &self.links.feed_forward,
            &before.links.feed_forward,
            &mut delta,
        );
        for kind in TABLES {
            let unit_key = |unit: u32| key(kind, &[unit]);
            map_delta(self.table(kind), before.table(kind), unit_key, &mut delta);
        }
        delta
    }
}

/// A row key's kind and unit ids.
pub(super) fn parse(row_key: &[u8]) -> Result<(u8, Vec<u32>), MappingError> {
    let kind = *row_key.first().ok_or(MappingError::Corrupt("empty key"))?;
    parse_key(row_key, if kind == FEED_FORWARD { 2 } else { 1 })
}

impl Core {
    fn install_row(&mut self, row_key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        if row_key == HEADER_KEY {
            return self.install_header(value);
        }
        let (kind, parts) = parse(row_key)?;
        match kind {
            UNIT => self.install_unit(parts[0], value),
            FEED_FORWARD => {
                let row = self.read_feed(value)?;
                self.links.feed_forward.insert((parts[0], parts[1]), row);
                Ok(())
            }
            3..=5 => {
                let row = self.read_code(value)?;
                self.table_mut(kind).insert(parts[0], row);
                Ok(())
            }
            _ => Err(MappingError::Corrupt("unknown grown row kind")),
        }
    }

    fn remove_row(&mut self, row_key: &[u8]) -> Result<(), MappingError> {
        let (kind, parts) = parse(row_key)?;
        let removed = match kind {
            UNIT => {
                let slot = self.units.slots.get_mut(parts[0] as usize);
                slot.and_then(Option::take).is_some()
            }
            FEED_FORWARD => {
                let links = &mut self.links.feed_forward;
                links.remove(&(parts[0], parts[1])).is_some()
            }
            3..=5 => self.table_mut(kind).remove(&parts[0]).is_some(),
            _ => false,
        };
        removed
            .then_some(())
            .ok_or(MappingError::Corrupt("delete of an absent row"))
    }
}

impl Core {
    fn blank_from(&self, header: &[u8]) -> Result<Self, MappingError> {
        let Header {
            mut grown, slots, ..
        } = read_header(header)?;
        if !self.same_setup(&grown) {
            return Err(MappingError::SetupMismatch);
        }
        grown.units.slots = vec![None; slots];
        Ok(grown)
    }

    pub(super) fn row_count(&self) -> usize {
        let links = &self.links;
        1 + self.units.live()
            + links.feed_forward.len()
            + links.recurrence.len()
            + links.gravity.len()
            + links.affinity.len()
    }

    pub(super) fn same_setup(&self, other: &Self) -> bool {
        self.config == other.config && self.seed == other.seed
    }

    fn row_bytes(&self) -> usize {
        let unit = 5 + 24 + floats_bytes(self.config.dimensions);
        let feed = self.links.feed_forward.values();
        let feed: usize = feed.map(|row| 9 + code_bytes(row.weights.len()) + 4).sum();
        let tables = TABLES.iter().flat_map(|&kind| self.table(kind).values());
        let tables: usize = tables.map(|row| 5 + code_bytes(row.len())).sum();
        1 + write_header(self).len() + unit * self.units.live() + feed + tables
    }
}

/// The rows are the published state's (`super::publish`): installing one
/// drops whatever was provisional.
impl RowState for Grown {
    fn rows(&self) -> Vec<Row> {
        self.published.all_rows()
    }

    fn delta(&self, before: &Self) -> Delta {
        self.published.changed_rows(&before.published)
    }

    fn blank_from(&self, header: &[u8]) -> Result<Self, MappingError> {
        self.published.blank_from(header).map(Self::from_core)
    }

    fn put_row(&mut self, row_key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        self.forget_provisional();
        self.published.install_row(row_key, value)
    }

    fn delete_row(&mut self, row_key: &[u8]) -> Result<(), MappingError> {
        self.forget_provisional();
        self.published.remove_row(row_key)
    }

    fn check_delta(&self, before: Option<&Self>, delta: &Delta) -> Result<(), MappingError> {
        let before = before.map(|was| &was.published);
        self.published.check_changes(before, delta)
    }
}

impl RowShape for Grown {
    fn row_count(&self) -> usize {
        self.published.row_count()
    }

    fn declared_rows(header: &[u8]) -> Result<usize, MappingError> {
        Ok(read_header(header)?.declared)
    }

    fn same_setup(&self, other: &Self) -> bool {
        self.published.same_setup(&other.published)
    }

    fn learned_events(&self) -> u64 {
        self.published.events
    }

    fn units(&self) -> usize {
        self.published.units.live()
    }

    fn row_bytes(&self) -> usize {
        self.published.row_bytes()
    }
}

impl Grown {
    /// The part of the setup a header row of this variant differs in from
    /// `self`'s, `None` for the same setup.
    ///
    /// # Errors
    /// Bytes that are not a header row of this variant.
    pub fn header_differs(&self, header: &[u8]) -> Result<Option<SetupPart>, MappingError> {
        let found = read_header(header)?.grown;
        Ok(SetupPart::of(
            found.config != self.published.config,
            found.seed != self.published.seed,
        ))
    }
}
