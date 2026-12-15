//! Whether a grown mapping's changed rows would install: the checks replay
//! and recovery make, on the rows one learn writes and on the rows its
//! removals could leave dangling, never on the whole state.
use super::super::codec::Reader;
use super::super::math::Code;
use super::super::rows::{Delta, HEADER_KEY};
use super::super::MappingError;
use super::codec::read_unit;
use super::links::NO_CONTEXT;
use super::rows::{parse, read_header, Header, FEED_FORWARD, UNIT};
use super::Core;

const DANGLING: MappingError = MappingError::Corrupt("a row names a missing unit");

impl Core {
    /// `delta` was written by `self.delta(before)` (every row of `self` for a
    /// first learn, `before` = `None`). Its header must parse and declare
    /// `self`'s slots and rows without dropping a live unit of `before`; each
    /// row it writes must parse and name only live units; no row may name a
    /// unit it removes. Rows it does not write are `before`'s, which were
    /// installed under these same checks.
    pub(super) fn check_changes(
        &self,
        before: Option<&Self>,
        delta: &Delta,
    ) -> Result<(), MappingError> {
        let Some(((key, header), rest)) = delta.put.split_first() else {
            return Err(MappingError::Truncated);
        };
        if key.as_slice() != HEADER_KEY {
            return Err(MappingError::Corrupt("a delta must start with the header"));
        }
        let Header {
            grown,
            slots,
            declared,
        } = read_header(header)?;
        if !self.same_setup(&grown) {
            return Err(MappingError::SetupMismatch);
        }
        let next = grown.units.next;
        if slots != self.units.slots.len()
            || declared != self.row_count()
            || next != self.units.next
        {
            return Err(MappingError::Corrupt("header differs from the state"));
        }
        let dropped =
            before.is_some_and(|was| was.units.slots.iter().skip(slots).any(Option::is_some));
        if dropped {
            return Err(MappingError::Corrupt("header drops a live unit"));
        }
        for (key, value) in rest {
            self.check_row(key, value)?;
        }
        for key in &delta.delete {
            self.check_removed(key)?;
        }
        Ok(())
    }
}

impl Core {
    fn live(&self, unit: u32) -> Result<(), MappingError> {
        if self.units.is_live(unit) {
            Ok(())
        } else {
            Err(DANGLING)
        }
    }

    fn live_code(&self, value: &[u8]) -> Result<(), MappingError> {
        let row = self.read_code(value)?;
        row.iter().try_for_each(|&(unit, _)| self.live(unit))
    }

    fn live_feed(&self, value: &[u8]) -> Result<(), MappingError> {
        let row = self.read_feed(value)?;
        row.weights
            .iter()
            .try_for_each(|&(unit, _)| self.live(unit))
    }
}

impl Core {
    fn check_row(&self, key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        let (kind, parts) = parse(key)?;
        match kind {
            UNIT => {
                let mut reader = Reader::plain(value);
                let unit = read_unit(&mut reader, &self.config)?;
                reader.finish()?;
                self.live(parts[0])?;
                self.sole_id(parts[0], unit.id)
            }
            FEED_FORWARD => {
                self.live_feed(value)?;
                if parts[0] != NO_CONTEXT {
                    self.live(parts[0])?;
                }
                self.live(parts[1])
            }
            3..=5 => {
                self.live_code(value)?;
                self.live(parts[0])
            }
            _ => Err(MappingError::Corrupt("unknown grown row kind")),
        }
    }
}

impl Core {
    /// The unit row at `slot` carries `id`: below the next id, and the id
    /// of no other live unit.
    fn sole_id(&self, slot: u32, id: u32) -> Result<(), MappingError> {
        let elsewhere = self.units.slot_of(id).is_some_and(|found| found != slot);
        if id >= self.units.next || elsewhere || self.units.id_at(slot) != Some(id) {
            return Err(MappingError::Corrupt("unit ids"));
        }
        Ok(())
    }
}

impl Core {
    /// A removed unit must be named by no connection left; other removals
    /// leave nothing behind.
    fn check_removed(&self, key: &[u8]) -> Result<(), MappingError> {
        let (kind, parts) = parse(key)?;
        if kind == UNIT && self.names(parts[0]) {
            return Err(DANGLING);
        }
        Ok(())
    }

    fn names(&self, unit: u32) -> bool {
        let in_row = |row: &Code| row.iter().any(|&(id, _)| id == unit);
        let links = &self.links;
        let fed = links.feed_forward.iter().any(|(&(context, input), row)| {
            context == unit || input == unit || in_row(&row.weights)
        });
        let tables = [&links.recurrence, &links.gravity, &links.affinity];
        fed || tables
            .iter()
            .any(|table| table.iter().any(|(&id, row)| id == unit || in_row(row)))
    }
}

#[cfg(test)]
impl super::Grown {
    /// Makes the published centre non-finite, as overflowing arithmetic
    /// would: for tests of the restorability check only.
    pub(crate) fn poison_centre(&mut self) {
        self.forget_provisional();
        self.published.centre.mean[0] = f32::INFINITY;
    }

    /// Empties the published slot of a unit a connection still names,
    /// leaving the connection: for tests of the restorability check only.
    pub(crate) fn drop_named_unit(&mut self) -> Option<u32> {
        self.forget_provisional();
        let (_, input) = *self.published.links.feed_forward.keys().next()?;
        self.published.units.slots[input as usize] = None;
        Some(input)
    }
}
