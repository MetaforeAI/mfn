//! The grown mapping's saved state. Maps are written in key order, so one
//! state has one encoding.
use super::super::codec::{Reader, Writer};
use super::super::math::{Centre, Code};
use super::super::MappingError;
use super::links::{FeedRow, Links, NO_CONTEXT};
use super::units::{Unit, Units};
use super::{Core, GrownConfig};
use std::collections::BTreeMap;

const MAGIC: &[u8; 8] = b"mfnl2grw";
/// Version 9 persists per-row support counts on feed-forward rows; version 8
/// had weights only. Version 8 grows a unit only from at least 4 alike inputs (`rho_birth`
/// and `gather` in place of `birth_below`). Version 7 holds only what enough distinct inputs each shaped, a
/// memory that keeps arriving and copies of one counted once, and nothing
/// near one recent input (`recent`); version 6 counted repeats and copies
/// apart. Version 6 held only what enough inputs each shaped (`provisional`:
/// shares); version 5 counted any input that moved a vector at all, and an
/// older state may hold a vector that rests on one input. Version 4 gave
/// every unit an id that is never reused (and the state the next id);
/// version 3 added event gravity. Older states are refused.
const VERSION: u16 = 9;

pub(super) fn write_config(writer: &mut Writer, config: &GrownConfig) {
    writer.len(config.dimensions);
    writer.len(config.max_units);
    writer.f32(config.rho_birth);
    writer.f32(config.gather);
    writer.f32(config.merge_above);
    writer.len(config.code_width);
    writer.len(config.fan_out);
    writer.f32(config.learning_rate);
    writer.f32(config.gravity);
    writer.f32(config.pull_budget);
    writer.f32(config.persistence);
    writer.f32(config.input_share);
    writer.f32(config.spread);
    writer.u64(config.idle_events);
    writer.f32(config.event_gravity);
    writer.f32(config.borrow);
}

fn write_units(writer: &mut Writer, units: &Units) {
    writer.u32(units.next);
    writer.len(units.slots.len());
    for slot in &units.slots {
        writer.u32(u32::from(slot.is_some()));
        if let Some(unit) = slot {
            writer.u32(unit.id);
            writer.u64(unit.won);
            writer.u64(unit.last);
            writer.f32(unit.pulled);
            writer.floats(&unit.centre);
        }
    }
}

fn write_links(writer: &mut Writer, links: &Links) {
    writer.len(links.feed_forward.len());
    for (&(context, input), row) in &links.feed_forward {
        writer.u32(context);
        writer.u32(input);
        writer.row(&row.weights);
        writer.u32(row.support);
    }
    for table in [&links.recurrence, &links.gravity, &links.affinity] {
        writer.len(table.len());
        for (&unit, row) in table {
            writer.u32(unit);
            writer.row(row);
        }
    }
}

pub(super) fn save(grown: &Core) -> Vec<u8> {
    let mut writer = Writer::new(MAGIC, VERSION);
    write_config(&mut writer, &grown.config);
    writer.u64(grown.seed);
    writer.u64(grown.events);
    writer.u64(grown.refused);
    writer.u64(grown.centre.count);
    writer.floats(&grown.centre.mean);
    write_units(&mut writer, &grown.units);
    write_links(&mut writer, &grown.links);
    writer.finish()
}

pub(super) fn read_config(reader: &mut Reader) -> Result<GrownConfig, MappingError> {
    let config = GrownConfig {
        dimensions: reader.len(0)?,
        max_units: reader.len(0)?,
        rho_birth: reader.f32()?,
        gather: reader.f32()?,
        merge_above: reader.f32()?,
        code_width: reader.len(0)?,
        fan_out: reader.len(0)?,
        learning_rate: reader.f32()?,
        gravity: reader.f32()?,
        pull_budget: reader.f32()?,
        persistence: reader.f32()?,
        input_share: reader.f32()?,
        spread: reader.f32()?,
        idle_events: reader.u64()?,
        event_gravity: reader.f32()?,
        borrow: reader.f32()?,
    };
    match config.fault() {
        None => Ok(config),
        Some(_) => Err(MappingError::Corrupt("grown configuration out of range")),
    }
}

fn read_units(reader: &mut Reader, config: &GrownConfig) -> Result<Units, MappingError> {
    let next = reader.u32()?;
    let count = reader.len(4)?;
    if count > config.max_units {
        return Err(MappingError::Corrupt("more unit slots than the bound"));
    }
    let mut slots = Vec::with_capacity(count);
    for _ in 0..count {
        let slot = match reader.u32()? {
            0 => None,
            1 => Some(read_unit(reader, config)?),
            _ => return Err(MappingError::Corrupt("unit slot flag")),
        };
        slots.push(slot);
    }
    let units = Units { slots, next };
    check_ids(&units)?;
    Ok(units)
}

/// Every live unit's id is below the next id and no two live units share
/// one.
pub(crate) fn check_ids(units: &Units) -> Result<(), MappingError> {
    let mut ids: Vec<u32> = units.slots.iter().flatten().map(|unit| unit.id).collect();
    ids.sort_unstable();
    let distinct = ids.windows(2).all(|pair| pair[0] != pair[1]);
    if !distinct || ids.last().is_some_and(|&last| last >= units.next) {
        return Err(MappingError::Corrupt("unit ids"));
    }
    Ok(())
}

pub(super) fn read_unit(reader: &mut Reader, config: &GrownConfig) -> Result<Unit, MappingError> {
    let id = reader.u32()?;
    let (won, last, pulled) = (reader.u64()?, reader.u64()?, reader.f32()?);
    let centre = reader.floats()?;
    if centre.len() != config.dimensions {
        return Err(MappingError::Corrupt("unit centre length"));
    }
    if !(pulled >= 0.0 && pulled <= config.pull_budget.max(0.0)) {
        return Err(MappingError::Corrupt("unit pull outside its budget"));
    }
    Ok(Unit {
        id,
        centre,
        won,
        last,
        pulled,
    })
}

/// A row naming only live units.
fn live_row(reader: &mut Reader, units: &Units) -> Result<Code, MappingError> {
    let bound = u32::try_from(units.slots.len()).expect("slots are bounded");
    let row = reader.row(bound)?;
    if row.iter().all(|&(unit, _)| units.is_live(unit)) {
        Ok(row)
    } else {
        Err(MappingError::Corrupt("a row names a missing unit"))
    }
}

fn read_table(reader: &mut Reader, units: &Units) -> Result<BTreeMap<u32, Code>, MappingError> {
    let count = reader.len(12)?;
    let mut table = BTreeMap::new();
    for _ in 0..count {
        let unit = reader.u32()?;
        let row = live_row(reader, units)?;
        let ascending = table.last_key_value().is_none_or(|(&last, _)| unit > last);
        if !units.is_live(unit) || !ascending {
            return Err(MappingError::Corrupt("table key"));
        }
        table.insert(unit, row);
    }
    Ok(table)
}

fn read_links(reader: &mut Reader, units: &Units) -> Result<Links, MappingError> {
    let count = reader.len(20)?;
    let mut feed_forward = BTreeMap::new();
    for _ in 0..count {
        let key = (reader.u32()?, reader.u32()?);
        let weights = live_row(reader, units)?;
        let support = reader.u32()?;
        let ascending = feed_forward
            .last_key_value()
            .is_none_or(|(&last, _)| key > last);
        let context_ok = key.0 == NO_CONTEXT || units.is_live(key.0);
        if !context_ok || !units.is_live(key.1) || !ascending {
            return Err(MappingError::Corrupt("feed-forward key"));
        }
        feed_forward.insert(key, FeedRow { weights, support });
    }
    let recurrence = read_table(reader, units)?;
    let gravity = read_table(reader, units)?;
    let affinity = read_table(reader, units)?;
    Ok(Links {
        feed_forward,
        recurrence,
        gravity,
        affinity,
    })
}

pub(super) fn restore(bytes: &[u8]) -> Result<Core, MappingError> {
    let mut reader = Reader::new(bytes, MAGIC, VERSION)?;
    let config = read_config(&mut reader)?;
    let (seed, events, refused, count) =
        (reader.u64()?, reader.u64()?, reader.u64()?, reader.u64()?);
    let mean = reader.floats()?;
    if mean.len() != config.dimensions {
        return Err(MappingError::Corrupt("centre length"));
    }
    let units = read_units(&mut reader, &config)?;
    let links = read_links(&mut reader, &units)?;
    reader.finish()?;
    Ok(Core {
        config,
        seed,
        events,
        refused,
        centre: Centre { mean, count },
        units,
        links,
    })
}
