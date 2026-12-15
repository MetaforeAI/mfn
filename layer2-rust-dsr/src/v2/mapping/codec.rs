//! The saved-state format: a magic, a version, then little-endian fields in
//! a fixed order. One state has exactly one encoding, so save -> restore ->
//! save is byte-identical.
use super::MappingError;

pub(crate) struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    pub(crate) fn new(magic: &[u8; 8], version: u16) -> Self {
        let mut bytes = magic.to_vec();
        bytes.extend_from_slice(&version.to_le_bytes());
        Self { bytes }
    }

    /// A writer for one row of a state: no magic, no version.
    pub(crate) fn plain() -> Self {
        Self { bytes: Vec::new() }
    }

    pub(crate) fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn len(&mut self, value: usize) {
        self.u64(value as u64);
    }

    pub(crate) fn f32(&mut self, value: f32) {
        self.u32(value.to_bits());
    }

    /// Length then values.
    pub(crate) fn floats(&mut self, values: &[f32]) {
        self.len(values.len());
        values.iter().for_each(|&value| self.f32(value));
    }

    /// Length then (unit, weight) pairs.
    pub(crate) fn row(&mut self, row: &[(u32, f32)]) {
        self.len(row.len());
        for &(unit, weight) in row {
            self.u32(unit);
            self.f32(weight);
        }
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    /// Checks the magic and the version.
    pub(crate) fn new(
        bytes: &'a [u8],
        magic: &[u8; 8],
        version: u16,
    ) -> Result<Self, MappingError> {
        let mut reader = Self { bytes };
        if reader.take(8)? != magic {
            return Err(MappingError::BadMagic);
        }
        let found = u16::from_le_bytes(reader.array()?);
        if found != version {
            return Err(MappingError::UnsupportedVersion(found));
        }
        Ok(reader)
    }

    /// A reader for one row of a state: no magic, no version.
    pub(crate) fn plain(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], MappingError> {
        if self.bytes.len() < count {
            return Err(MappingError::Truncated);
        }
        let (head, rest) = self.bytes.split_at(count);
        self.bytes = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], MappingError> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    pub(crate) fn u32(&mut self) -> Result<u32, MappingError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, MappingError> {
        Ok(u64::from_le_bytes(self.array()?))
    }
}

impl<'a> Reader<'a> {
    /// A length no larger than the bytes left could hold at `item` bytes each.
    pub(crate) fn len(&mut self, item: usize) -> Result<usize, MappingError> {
        let length = usize::try_from(self.u64()?).map_err(|_| MappingError::Truncated)?;
        if length.saturating_mul(item) > self.bytes.len() {
            return Err(MappingError::Truncated);
        }
        Ok(length)
    }

    /// A finite float.
    pub(crate) fn f32(&mut self) -> Result<f32, MappingError> {
        let value = f32::from_bits(self.u32()?);
        if value.is_finite() {
            Ok(value)
        } else {
            Err(MappingError::Corrupt("non-finite weight"))
        }
    }
}

impl Reader<'_> {
    pub(crate) fn floats(&mut self) -> Result<Vec<f32>, MappingError> {
        let length = self.len(4)?;
        (0..length).map(|_| self.f32()).collect()
    }

    /// A row whose units ascend strictly and stay below `units`.
    pub(crate) fn row(&mut self, units: u32) -> Result<Vec<(u32, f32)>, MappingError> {
        let length = self.len(8)?;
        let mut row = Vec::with_capacity(length);
        for _ in 0..length {
            let unit = self.u32()?;
            let ascending = row.last().is_none_or(|&(last, _)| unit > last);
            if unit >= units || !ascending {
                return Err(MappingError::Corrupt("row units out of order or range"));
            }
            row.push((unit, self.f32()?));
        }
        Ok(row)
    }

    /// Refuses trailing bytes.
    pub(crate) fn finish(self) -> Result<(), MappingError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(MappingError::Corrupt("trailing bytes"))
        }
    }
}
