//! Rows: a state written as rows rebuilds byte-identically, an event's
//! delta applied to the state before it gives the state after it exactly,
//! a header of another setup is refused before anything is allocated, and
//! the row byte count is computed without encoding.
use super::{grown, member, sparse, vector, Events, DIMENSIONS};
use crate::v2::mapping::grown::{Grown, GrownConfig};
use crate::v2::mapping::rows::{apply, from_rows, HEADER_KEY};
use crate::v2::mapping::sparse::{Sparse, SparseConfig};
use crate::v2::mapping::{Event, MappingError, RowShape, RowState, Stream};

fn rebuilds<M: RowState + std::fmt::Debug>(mut mapping: M) {
    for round in 0..3 {
        let rows = mapping.rows();
        assert_eq!(rows[0].0, HEADER_KEY);
        assert!(
            rows.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "keys ascend"
        );
        assert_eq!(mapping.row_count(), rows.len());
        let bytes: usize = rows.iter().map(|(k, v)| k.len() + v.len()).sum();
        assert_eq!(mapping.row_bytes(), bytes, "row bytes without encoding");
        let rebuilt = from_rows(&mapping, &rows).expect("rows rebuild");
        assert_eq!(rebuilt.save(), mapping.save(), "round {round}");
        Events::new(60, round).teach(&mut mapping);
    }
}

#[test]
fn grown_rebuilds_from_its_rows() {
    rebuilds(grown());
}

#[test]
fn sparse_rebuilds_from_its_rows() {
    rebuilds(sparse());
}

/// Every event: the delta applied to a copy of the state before it gives the
/// state after it, byte for byte. Returns the deletes seen.
fn deltas_replay<M: RowState>(mut mapping: M, events: usize, seed: u64) -> usize {
    let mut stream = Stream::new(seed, 17);
    // Members of more concepts than the bound holds, so units are born,
    // merged and retired (a unit is born only from enough alike inputs).
    let concepts: Vec<Vec<f32>> = (0..10).map(|_| vector(&mut stream)).collect();
    let mut deletes = 0;
    for step in 0..events {
        let vectors: Vec<Vec<f32>> = (0..4)
            .map(|_| member(&concepts[stream.below(concepts.len())], &mut stream))
            .collect();
        let context = [vectors[1].as_slice(), vectors[2].as_slice()];
        let used = [vectors[3].as_slice()];
        let before = mapping.clone();
        mapping.learn(&Event {
            input: &vectors[0],
            context: &context[..step % 3],
            used: &used[..step % 2],
        });
        let delta = mapping.delta(&before);
        mapping
            .check_delta(Some(&before), &delta)
            .expect("every learned delta passes the restore check");
        deletes += delta.delete.len();
        let keys: Vec<&Vec<u8>> = delta.put.iter().map(|(key, _)| key).collect();
        assert!(keys.windows(2).all(|pair| pair[0] < pair[1]), "puts ascend");
        let mut replayed = before;
        apply(&mut replayed, &delta).expect("a delta applies");
        assert_eq!(replayed.save(), mapping.save(), "event {step}");
    }
    mapping.validate().expect("the state stays consistent");
    deletes
}

#[test]
fn grown_deltas_replay_exactly_through_births_merges_and_retirements() {
    let config = GrownConfig {
        max_units: 6,
        idle_events: 0,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    let deletes = deltas_replay(Grown::new(config, 5).unwrap(), 300, 1);
    assert!(deletes > 0, "retirements and merges must delete rows");
    deltas_replay(grown(), 150, 2);
}

#[test]
fn sparse_deltas_replay_exactly() {
    assert_eq!(deltas_replay(sparse(), 150, 3), 0, "sparse never deletes");
}

#[test]
fn a_delta_writes_only_what_changed() {
    let mut mapping = sparse();
    Events::new(20, 6).teach(&mut mapping);
    let before = mapping.clone();
    Events::new(1, 7).teach(&mut mapping);
    let delta = mapping.delta(&before);
    assert!(delta.put.len() < mapping.row_count(), "{}", delta.put.len());
    let unchanged = mapping.delta(&mapping);
    assert_eq!(
        unchanged.put.len(),
        1,
        "an unchanged state writes its header"
    );
    assert!(unchanged.delete.is_empty());
}

fn refuses_other_setups<M: RowState + std::fmt::Debug>(mine: M, other: M) {
    let header = other.rows().swap_remove(0).1;
    assert_eq!(
        mine.blank_from(&header).unwrap_err(),
        MappingError::SetupMismatch
    );
    let mut target = mine.clone();
    let error = target.put_row(HEADER_KEY, &header).unwrap_err();
    assert_eq!(error, MappingError::SetupMismatch);
    let mut rows = other.rows();
    rows.remove(0);
    let missing = from_rows(&mine, &rows);
    assert!(missing.is_err(), "rows without a header are refused");
}

#[test]
fn headers_of_another_seed_or_configuration_are_refused() {
    let seeded = Grown::new(GrownConfig::for_dimensions(DIMENSIONS), 99).unwrap();
    refuses_other_setups(grown(), seeded);
    let wider = GrownConfig {
        fan_out: 3,
        ..GrownConfig::for_dimensions(DIMENSIONS)
    };
    refuses_other_setups(grown(), Grown::new(wider, 7).unwrap());
    let config = SparseConfig {
        units: 48,
        ..SparseConfig::for_dimensions(DIMENSIONS)
    };
    refuses_other_setups(sparse(), Sparse::new(config, 8).unwrap());
    let foreign = grown().rows().swap_remove(0).1;
    assert!(matches!(
        sparse().blank_from(&foreign),
        Err(MappingError::BadMagic)
    ));
}

#[test]
fn rows_missing_or_extra_are_refused() {
    let mut mapping = grown();
    Events::new(40, 8).teach(&mut mapping);
    let mut rows = mapping.rows();
    rows.pop();
    assert!(from_rows(&mapping, &rows).is_err(), "a missing row");
    let mut sparse_rows = sparse().rows();
    sparse_rows.remove(3);
    assert!(
        from_rows(&sparse(), &sparse_rows).is_err(),
        "a missing column"
    );
    let mut delta = mapping.delta(&mapping);
    delta.delete.push(vec![4, 0, 0, 0, 200]);
    assert!(
        apply(&mut mapping.clone(), &delta).is_err(),
        "an absent delete"
    );
}
