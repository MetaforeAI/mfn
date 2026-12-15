//! The sparse mapping as rows. Keys: `[0]` header; `[1, column]` a column's
//! feed-forward weights; `[2, column]` its lateral weights; `[3, cell]` a
//! cell's context weights, output weights and use count (ids big-endian
//! u32). Every row always exists: the population is fixed, so no row is
//! ever deleted.
use super::super::codec::{Reader, Writer};
use super::super::math::Centre;
use super::super::rows::{
    floats_bytes, key, parse_key, same_bits, Delta, Row, RowShape, RowState, SetupPart, HEADER_KEY,
};
use super::super::MappingError;
use super::codec::{read_config, write_config};
use super::{Sparse, SparseConfig};

const HEADER_MAGIC: &[u8; 8] = b"mfnl2spH";
/// Version 4: repeats and copies of an input count once and nothing near
/// one recent input is published (`recent`); older rows may hold a centre
/// or a column that is one memory and are refused.
const ROW_VERSION: u16 = 4;
const FEED: u8 = 1;
const LATERAL: u8 = 2;
const CELL: u8 = 3;

fn write_header(sparse: &Sparse) -> Vec<u8> {
    let mut writer = Writer::new(HEADER_MAGIC, ROW_VERSION);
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
    writer.len(sparse.row_count());
    writer.finish()
}

struct Header {
    config: SparseConfig,
    seed: u64,
    events: u64,
    refused: u64,
    centre: Centre,
    declared: usize,
}

fn read_header(value: &[u8]) -> Result<Header, MappingError> {
    let mut reader = Reader::new(value, HEADER_MAGIC, ROW_VERSION)?;
    let config = read_config(&mut reader)?;
    let (seed, events, refused, count) =
        (reader.u64()?, reader.u64()?, reader.u64()?, reader.u64()?);
    let mean = reader.floats()?;
    let declared = reader.len(0)?;
    reader.finish()?;
    if mean.len() != config.dimensions {
        return Err(MappingError::Corrupt("sparse header shape"));
    }
    let centre = Centre { mean, count };
    Ok(Header {
        config,
        seed,
        events,
        refused,
        centre,
        declared,
    })
}

/// The state a header describes, every weight zero. Allocates only after
/// the caller has checked the header's setup.
fn blank(header: Header) -> Sparse {
    let config = header.config;
    let cells = config.units * config.cells;
    Sparse {
        config,
        seed: header.seed,
        events: header.events,
        refused: header.refused,
        centre: header.centre,
        feed: vec![0.0; config.units * config.dimensions],
        lateral: vec![0.0; config.units * config.units],
        cell_context: vec![0.0; cells * (config.units + 1)],
        cell_output: vec![0.0; cells * config.units],
        cell_use: vec![0; cells],
        live: None,
    }
}

fn floats_value(values: &[f32]) -> Vec<u8> {
    let mut writer = Writer::plain();
    writer.floats(values);
    writer.finish()
}

/// Exactly `width` finite floats.
fn read_exact(reader: &mut Reader, width: usize) -> Result<Vec<f32>, MappingError> {
    let values = reader.floats()?;
    if values.len() != width {
        return Err(MappingError::Corrupt("row length"));
    }
    Ok(values)
}

/// A cell row: its context weights, output weights and use count.
struct CellRow {
    context: Vec<f32>,
    output: Vec<f32>,
    used: u32,
}

fn read_cell(value: &[u8], units: usize) -> Result<CellRow, MappingError> {
    let mut reader = Reader::plain(value);
    let context = read_exact(&mut reader, units + 1)?;
    let output = read_exact(&mut reader, units)?;
    let used = reader.u32()?;
    reader.finish()?;
    Ok(CellRow {
        context,
        output,
        used,
    })
}

fn read_floats(value: &[u8], width: usize) -> Result<Vec<f32>, MappingError> {
    let mut reader = Reader::plain(value);
    let values = read_exact(&mut reader, width)?;
    reader.finish()?;
    Ok(values)
}

fn id(index: usize) -> u32 {
    u32::try_from(index).expect("columns and cells are bounded below u32::MAX")
}

impl Sparse {
    fn feed_row(&self, column: usize) -> &[f32] {
        let width = self.config.dimensions;
        &self.feed[column * width..(column + 1) * width]
    }

    fn lateral_row(&self, column: usize) -> &[f32] {
        let width = self.config.units;
        &self.lateral[column * width..(column + 1) * width]
    }

    fn cell_rows(&self, cell: usize) -> (&[f32], &[f32]) {
        let (context, output) = (self.config.units + 1, self.config.units);
        (
            &self.cell_context[cell * context..(cell + 1) * context],
            &self.cell_output[cell * output..(cell + 1) * output],
        )
    }

    fn cell_value(&self, cell: usize) -> Vec<u8> {
        let (context, output) = self.cell_rows(cell);
        let mut writer = Writer::plain();
        writer.floats(context);
        writer.floats(output);
        writer.u32(self.cell_use[cell]);
        writer.finish()
    }

    fn same_cell(&self, other: &Self, cell: usize) -> bool {
        let (context, output) = self.cell_rows(cell);
        let (was_context, was_output) = other.cell_rows(cell);
        self.cell_use[cell] == other.cell_use[cell]
            && same_bits(context, was_context)
            && same_bits(output, was_output)
    }
}

impl Sparse {
    fn install_header(&mut self, value: &[u8]) -> Result<(), MappingError> {
        let header = read_header(value)?;
        if header.config != self.config || header.seed != self.seed {
            return Err(MappingError::SetupMismatch);
        }
        self.events = header.events;
        self.refused = header.refused;
        self.centre = header.centre;
        Ok(())
    }

    fn install_cell(&mut self, cell: usize, value: &[u8]) -> Result<(), MappingError> {
        let (context, output) = (self.config.units + 1, self.config.units);
        let row = read_cell(value, self.config.units)?;
        self.cell_context[cell * context..(cell + 1) * context].copy_from_slice(&row.context);
        self.cell_output[cell * output..(cell + 1) * output].copy_from_slice(&row.output);
        self.cell_use[cell] = row.used;
        Ok(())
    }

    fn width(&self, kind: u8) -> usize {
        match kind {
            FEED => self.config.dimensions,
            _ => self.config.units,
        }
    }

    fn install_floats(&mut self, kind: u8, index: usize, value: &[u8]) -> Result<(), MappingError> {
        let width = self.width(kind);
        let values = read_floats(value, width)?;
        let array = match kind {
            FEED => &mut self.feed,
            _ => &mut self.lateral,
        };
        array[index * width..(index + 1) * width].copy_from_slice(&values);
        Ok(())
    }
}

impl Sparse {
    /// A changed row parses as `install_row` would install it.
    fn check_row(&self, row_key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        let (kind, parts) = parse_key(row_key, 1)?;
        let index = parts[0] as usize;
        match kind {
            FEED | LATERAL if index < self.config.units => {
                read_floats(value, self.width(kind)).map(|_| ())
            }
            CELL if index < self.cell_use.len() => read_cell(value, self.config.units).map(|_| ()),
            _ => Err(MappingError::Corrupt("unknown sparse row")),
        }
    }

    /// The population is fixed: every row always exists, so a delta's
    /// header must declare `self`'s row count, its rows must parse, and it
    /// may remove nothing.
    fn check_changes(&self, delta: &Delta) -> Result<(), MappingError> {
        let Some(((key, header), rest)) = delta.put.split_first() else {
            return Err(MappingError::Truncated);
        };
        if key.as_slice() != HEADER_KEY {
            return Err(MappingError::Corrupt("a delta must start with the header"));
        }
        let header = read_header(header)?;
        if header.config != self.config || header.seed != self.seed {
            return Err(MappingError::SetupMismatch);
        }
        if header.declared != self.row_count() || !delta.delete.is_empty() {
            return Err(MappingError::Corrupt("header differs from the state"));
        }
        rest.iter()
            .try_for_each(|(key, value)| self.check_row(key, value))
    }
}

impl Sparse {
    fn all_rows(&self) -> Vec<Row> {
        let mut rows = vec![(HEADER_KEY.to_vec(), write_header(self))];
        for column in 0..self.config.units {
            rows.push((
                key(FEED, &[id(column)]),
                floats_value(self.feed_row(column)),
            ));
        }
        for column in 0..self.config.units {
            let row = self.lateral_row(column);
            rows.push((key(LATERAL, &[id(column)]), floats_value(row)));
        }
        let cells = 0..self.cell_use.len();
        rows.extend(cells.map(|cell| (key(CELL, &[id(cell)]), self.cell_value(cell))));
        rows
    }

    fn changed_rows(&self, before: &Self) -> Delta {
        let mut put = vec![(HEADER_KEY.to_vec(), write_header(self))];
        for column in 0..self.config.units {
            let row = self.feed_row(column);
            if !same_bits(row, before.feed_row(column)) {
                put.push((key(FEED, &[id(column)]), floats_value(row)));
            }
        }
        for column in 0..self.config.units {
            let row = self.lateral_row(column);
            if !same_bits(row, before.lateral_row(column)) {
                put.push((key(LATERAL, &[id(column)]), floats_value(row)));
            }
        }
        for cell in 0..self.cell_use.len() {
            if !self.same_cell(before, cell) {
                put.push((key(CELL, &[id(cell)]), self.cell_value(cell)));
            }
        }
        let delete = Vec::new();
        Delta { put, delete }
    }
}

impl Sparse {
    fn install_row(&mut self, row_key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        if row_key == HEADER_KEY {
            return self.install_header(value);
        }
        let (kind, parts) = parse_key(row_key, 1)?;
        let index = parts[0] as usize;
        match kind {
            FEED | LATERAL if index < self.config.units => self.install_floats(kind, index, value),
            CELL if index < self.cell_use.len() => self.install_cell(index, value),
            _ => Err(MappingError::Corrupt("unknown sparse row")),
        }
    }
}

impl RowState for Sparse {
    fn rows(&self) -> Vec<Row> {
        self.all_rows()
    }

    fn delta(&self, before: &Self) -> Delta {
        self.changed_rows(before)
    }

    fn blank_from(&self, header: &[u8]) -> Result<Self, MappingError> {
        let header = read_header(header)?;
        if header.config != self.config || header.seed != self.seed {
            return Err(MappingError::SetupMismatch);
        }
        Ok(blank(header))
    }

    /// Installing a row drops whatever was provisional, as a restart does.
    fn put_row(&mut self, row_key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        self.live = None;
        self.install_row(row_key, value)
    }

    fn delete_row(&mut self, _key: &[u8]) -> Result<(), MappingError> {
        Err(MappingError::Corrupt(
            "a sparse mapping never deletes a row",
        ))
    }

    fn check_delta(&self, _before: Option<&Self>, delta: &Delta) -> Result<(), MappingError> {
        self.check_changes(delta)
    }
}

impl RowShape for Sparse {
    fn row_count(&self) -> usize {
        1 + 2 * self.config.units + self.cell_use.len()
    }

    fn declared_rows(header: &[u8]) -> Result<usize, MappingError> {
        Ok(read_header(header)?.declared)
    }

    fn same_setup(&self, other: &Self) -> bool {
        self.config == other.config && self.seed == other.seed
    }

    fn learned_events(&self) -> u64 {
        self.events
    }

    fn units(&self) -> usize {
        self.config.units
    }

    fn row_bytes(&self) -> usize {
        let (units, dimensions) = (self.config.units, self.config.dimensions);
        let feed = units * (5 + floats_bytes(dimensions));
        let lateral = units * (5 + floats_bytes(units));
        let cell = 5 + floats_bytes(units + 1) + floats_bytes(units) + 4;
        1 + write_header(self).len() + feed + lateral + cell * self.cell_use.len()
    }
}

impl Sparse {
    /// The part of the setup a header row of this variant differs in from
    /// `self`'s, `None` for the same setup.
    ///
    /// # Errors
    /// Bytes that are not a header row of this variant.
    pub fn header_differs(&self, header: &[u8]) -> Result<Option<SetupPart>, MappingError> {
        let found = read_header(header)?;
        Ok(SetupPart::of(
            found.config != self.config,
            found.seed != self.seed,
        ))
    }
}
