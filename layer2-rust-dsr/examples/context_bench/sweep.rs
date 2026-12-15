//! The tune-split sweep that chose event gravity's two parameters, run as
//! `context_bench <vectors> <seeds> <dir> <epochs> tune sweep`. For every
//! grid point on top of "grav none" (code gravity off, so event gravity is
//! measured alone) it prints the tune-split acc@1 by activation on the full
//! data (every query) and on the scarce pairs at each N, and their mean:
//! the criterion. The test split is never read here.
use super::arms::evaluate;
use super::data::Corpus;
use super::gravity::{scarce_at, without_code_gravity};
use super::report::summarize;
use super::scarce::{ALL, SCARCE_EVENTS};
use super::task::Part;
use super::variants::{teach, Activations};
use super::{valid, Round};
use anyhow::{bail, Result};
use mfn_layer2_dsr::v2::mapping::grown::{Grown, GrownConfig};

const EVENT_RATES: [f32; 2] = [0.1, 0.3];
const BORROWS: [f32; 3] = [0.25, 1.0, 4.0];

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

/// Mean tune-split acc@1 by activation over every query, full data.
fn full_hit(config: GrownConfig, corpus: &Corpus, rounds: &[Round], epochs: usize) -> f64 {
    let hits: Vec<f64> = rounds
        .iter()
        .map(|round| {
            let mut mapping = valid(Grown::new(config, round.seed));
            teach(&mut mapping, corpus, &round.task.events(epochs, round.seed));
            let scorer = Activations(&mapping);
            let found = evaluate(&scorer, corpus, &round.task, round.report, round.reported());
            summarize(&found).hit
        })
        .collect();
    mean(&hits)
}

/// The full-data hit, then the scarce hit at each N below "all".
fn readings(config: GrownConfig, corpus: &Corpus, rounds: &[Round], epochs: usize) -> Vec<f64> {
    let mut found = vec![full_hit(config, corpus, rounds, epochs)];
    for keep in SCARCE_EVENTS.into_iter().filter(|&keep| keep != ALL) {
        let [rows, _] = scarce_at("sweep", config, corpus, rounds, epochs, keep);
        found.push(mean(&rows.seeds.iter().map(|s| s.hit).collect::<Vec<_>>()));
    }
    found
}

pub fn sweep(corpus: &Corpus, rounds: &[Round], epochs: usize) -> Result<()> {
    if rounds.iter().any(|round| round.report != Part::Tune) {
        bail!("the sweep reads the tune split only: pass tune");
    }
    let none = without_code_gravity(corpus.dimensions);
    let mut grid = vec![(0.0, 0.0)];
    grid.extend(EVENT_RATES.iter().flat_map(|&r| BORROWS.map(|b| (r, b))));
    println!("event_gravity borrow | full  N=0   N=1   N=2   N=4  | mean (tune acc@1, activation)");
    for (event_gravity, borrow) in grid {
        let config = GrownConfig {
            event_gravity,
            borrow,
            ..none
        };
        let found = readings(config, corpus, rounds, epochs);
        let cells: Vec<String> = found.iter().map(|hit| format!("{hit:.3}")).collect();
        println!(
            "{event_gravity:>13} {borrow:>6} | {} | {:.3}",
            cells.join(" "),
            mean(&found)
        );
    }
    Ok(())
}
