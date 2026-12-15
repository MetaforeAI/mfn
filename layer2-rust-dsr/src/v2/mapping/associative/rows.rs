//! Grown's sorted rows, with a tagged configuration header and one absolute
//! fixed-size row of head weights. Recovery never replays training.
use super::super::rows::{Delta, Row, RowShape, RowState, SetupPart, HEADER_KEY};
use super::super::{grown::Grown, MappingError};
use super::{codec, Associative, Head};

const HEAD: &[u8] = &[255];

impl Associative {
    /// # Errors
    /// A malformed or foreign variant's header.
    pub fn header_differs(&self, header: &[u8]) -> Result<Option<SetupPart>, MappingError> {
        let frame = codec::header(header)?;
        if frame.mode != self.mode {
            return Err(MappingError::BadMagic);
        }
        let wrapped = SetupPart::of(frame.dimensions != self.dimensions, frame.seed != self.seed);
        Ok(wrapped.or(self.base.header_differs(frame.inner)?))
    }

    fn own_header<'a>(&self, header: &'a [u8]) -> Result<&'a [u8], MappingError> {
        if self.header_differs(header)?.is_some() {
            return Err(MappingError::SetupMismatch);
        }
        Ok(codec::header(header)?.inner)
    }

    fn install_row(&mut self, key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        if key == HEAD {
            self.head.install(value)?;
            self.head_present = true;
        } else if key == HEADER_KEY {
            let inner = self.own_header(value)?;
            self.base.put_row(key, inner)?;
        } else {
            self.base.put_row(key, value)?;
        }
        Ok(())
    }
}

impl Associative {
    fn wrap(&self, rows: &mut Vec<Row>, with_head: bool) {
        rows[0].1 = codec::frame(self, &rows[0].1);
        if with_head {
            rows.push((HEAD.to_vec(), self.head.encode()));
        }
    }

    fn nested_delta(&self, before: Option<&Self>, delta: &Delta) -> Result<Delta, MappingError> {
        let Some(((key, header), body)) = delta.put.split_first() else {
            return Err(MappingError::Truncated);
        };
        if key.as_slice() != HEADER_KEY {
            return Err(MappingError::Corrupt("missing header"));
        }
        let mut inner = vec![(key.clone(), self.own_header(header)?.to_vec())];
        let (body, row) = match body.split_last() {
            Some(((key, value), rest)) if key.as_slice() == HEAD => (rest, Some(value)),
            _ => (body, None),
        };
        if let Some(value) = row {
            if *value != self.head.encode() {
                return Err(MappingError::Corrupt("wrong head row"));
            }
        } else if before.is_none_or(|was| was.head != self.head) {
            return Err(MappingError::Corrupt("missing changed head"));
        }
        inner.extend_from_slice(body);
        Ok(Delta {
            put: inner,
            delete: delta.delete.clone(),
        })
    }
}

impl RowState for Associative {
    fn rows(&self) -> Vec<Row> {
        let mut rows = self.base.rows();
        self.wrap(&mut rows, self.head_present);
        rows
    }

    fn delta(&self, before: &Self) -> Delta {
        let mut delta = self.base.delta(&before.base);
        self.wrap(
            &mut delta.put,
            !before.head_present || self.head != before.head,
        );
        delta
    }

    fn blank_from(&self, header: &[u8]) -> Result<Self, MappingError> {
        let base = self.base.blank_from(self.own_header(header)?)?;
        Ok(Self {
            mode: self.mode,
            dimensions: self.dimensions,
            seed: self.seed,
            base,
            head: Head::new(self.dimensions, self.seed),
            head_present: false,
        })
    }

    fn put_row(&mut self, key: &[u8], value: &[u8]) -> Result<(), MappingError> {
        self.install_row(key, value)
    }

    fn delete_row(&mut self, key: &[u8]) -> Result<(), MappingError> {
        if key == HEAD {
            return Err(MappingError::Corrupt("head cannot be deleted"));
        }
        self.base.delete_row(key)
    }

    fn check_delta(&self, before: Option<&Self>, delta: &Delta) -> Result<(), MappingError> {
        self.check_head()?;
        if before.is_some_and(|was| !self.same_setup(was)) {
            return Err(MappingError::SetupMismatch);
        }
        let inner = self.nested_delta(before, delta)?;
        self.base.check_delta(before.map(|was| &was.base), &inner)
    }
}

impl RowShape for Associative {
    fn row_count(&self) -> usize {
        self.base.row_count() + usize::from(self.head_present)
    }
    fn declared_rows(header: &[u8]) -> Result<usize, MappingError> {
        let count = Grown::declared_rows(codec::header(header)?.inner)?;
        count
            .checked_add(1)
            .ok_or(MappingError::Corrupt("row count overflow"))
    }
    fn validate(&self) -> Result<(), MappingError> {
        self.base.validate()?;
        self.check_head()
    }
    fn same_setup(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.seed == other.seed
            && self.dimensions == other.dimensions
            && self.base.same_setup(&other.base)
    }
    fn learned_events(&self) -> u64 {
        self.base.learned_events()
    }
    fn units(&self) -> usize {
        self.base.units()
    }
    fn row_bytes(&self) -> usize {
        self.base.row_bytes() + codec::PREFIX + self.head.data_len() + HEAD.len()
    }
}
