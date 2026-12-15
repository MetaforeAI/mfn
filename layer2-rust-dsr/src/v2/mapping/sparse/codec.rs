//! The sparse mapping's saved state: configuration, counters, then every
//! dense weight array in a fixed order.
use super::super::codec::{Reader, Writer};
use super::super::math::Centre;
use super::super::MappingError;
use super::{Sparse, SparseConfig};

const MAGIC: &[u8; 8] = b"mfnl2spr";
/// Version 4 counts repeats and copies of an input once and publishes
/// nothing near one recent input (`recent`); version 3 counted them apart.
/// Version 3 held only what enough inputs each shaped (`provisional`:
/// shares); version 2 counted any input that moved a column at all and
/// version 1 every move, so either may hold a column moved by one input.
const VERSION: u16 = 4;

pub(super) fn write_config(writer: &mut Writer, config: &SparseConfig) {
    for count in [config.dimensions, config.units, config.active, config.cells] {
        writer.len(count);
    }
    let rates = [config.learning_rate, config.feed_rate, config.persistence];
    for value in rates
        .into_iter()
        .chain([config.input_share, config.match_floor])
    {
        writer.f32(value);
    }
}

pub(super) fn save(sparse: &Sparse) -> Vec<u8> {
    let mut writer = Writer::new(MAGIC, VERSION);
    write_config(&mut writer, &sparse.config);
    for counter in [
        sparse.seed,
        sparse.events,
        sparse.refused,
        sparse.centre.count,
    ] {
        writer.u64(counter);
    }
    writer.floats(&sparse.centre.mean);
    for array in [
        &sparse.feed,
        &sparse.lateral,
        &sparse.cell_context,
        &sparse.cell_output,
    ] {
        writer.floats(array);
    }
    writer.len(sparse.cell_use.len());
    sparse.cell_use.iter().for_each(|&used| writer.u32(used));
    writer.finish()
}

pub(super) fn read_config(reader: &mut Reader) -> Result<SparseConfig, MappingError> {
    let config = SparseConfig {
        dimensions: reader.len(0)?,
        units: reader.len(0)?,
        active: reader.len(0)?,
        cells: reader.len(0)?,
        learning_rate: reader.f32()?,
        feed_rate: reader.f32()?,
        persistence: reader.f32()?,
        input_share: reader.f32()?,
        match_floor: reader.f32()?,
    };
    match config.fault() {
        None => Ok(config),
        Some(_) => Err(MappingError::Corrupt("sparse configuration out of range")),
    }
}

/// A float array of exactly `expected` values.
fn exact(reader: &mut Reader, expected: usize) -> Result<Vec<f32>, MappingError> {
    let values = reader.floats()?;
    if values.len() == expected {
        Ok(values)
    } else {
        Err(MappingError::Corrupt("weight array length"))
    }
}

pub(super) fn restore(bytes: &[u8]) -> Result<Sparse, MappingError> {
    let mut reader = Reader::new(bytes, MAGIC, VERSION)?;
    let config = read_config(&mut reader)?;
    let (seed, events, refused, count) =
        (reader.u64()?, reader.u64()?, reader.u64()?, reader.u64()?);
    let cells = config.units.saturating_mul(config.cells);
    let mean = exact(&mut reader, config.dimensions)?;
    let feed = exact(&mut reader, config.units.saturating_mul(config.dimensions))?;
    let lateral = exact(&mut reader, config.units.saturating_mul(config.units))?;
    let cell_context = exact(&mut reader, cells.saturating_mul(config.units + 1))?;
    let cell_output = exact(&mut reader, cells.saturating_mul(config.units))?;
    if reader.len(4)? != cells {
        return Err(MappingError::Corrupt("cell use length"));
    }
    let cell_use = (0..cells)
        .map(|_| reader.u32())
        .collect::<Result<Vec<_>, _>>()?;
    reader.finish()?;
    Ok(Sparse {
        config,
        seed,
        events,
        refused,
        centre: Centre { mean, count },
        feed,
        lateral,
        cell_context,
        cell_output,
        cell_use,
        live: None,
    })
}
