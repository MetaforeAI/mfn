//! Learning in a grown mapping: place every embedding, move the unit it is
//! most like or let it wait for a birth (`super::gather`), apply gravity and
//! merges, then the Hebbian updates. Every move of a
//! vector records the shares it moved with as provisional
//! (`super::publish`); an embedding at the centre (no direction once the
//! mean is taken off: the first embedding a mapping ever sees) founds and
//! moves nothing, and one already at the unit it wins does not move it.
use super::super::math::{cosine, dot, merge_codes, Code};
use super::super::provisional::fingerprint;
use super::super::recent::{Admitted, SAME_INPUT};
use super::super::{event_embeddings, Event};
use super::links::Rule;
use super::publish::Provisional;
use super::Core;

/// The slowest a winning centre ever moves toward what it won.
pub(crate) const WIN_RATE_FLOOR: f32 = 0.02;

impl Core {
    fn rule(&self) -> Rule {
        Rule {
            rate: self.config.learning_rate,
            fan_out: self.config.fan_out,
        }
    }

    /// The centre observes every new embedding of the event (not a recent
    /// input or a copy of one: `super::super::recent`), then each is placed
    /// under the fingerprint that stands for it: it founds or moves a unit
    /// (unless it already moved that unit since its last publication), and
    /// gravity acts on its code. What each moves is recorded in
    /// `provisional`.
    fn place_all(&mut self, event: &Event, provisional: &mut Provisional) {
        let embeddings: Vec<&[f32]> = event_embeddings(event).collect();
        let admitted: Vec<Admitted> = (embeddings.iter())
            .map(|embedding| provisional.recent.admit(embedding, fingerprint(embedding)))
            .collect();
        for (&embedding, admitted) in embeddings.iter().zip(&admitted) {
            if admitted.new {
                self.centre.observe(embedding);
                provisional.centre.observe(embedding, admitted.print);
            }
        }
        for (&embedding, admitted) in embeddings.iter().zip(&admitted) {
            let placed = self.centre.place(embedding);
            if placed.iter().all(|&value| value == 0.0) {
                continue;
            }
            if self.cover(embedding, &placed, admitted.print, provisional) {
                self.gravitate(&placed, provisional);
            }
        }
    }
}

impl Core {
    /// Placement-only provisional warm-up: admits embeddings into `recent`,
    /// observes uncovered embeddings (or all when the centre is still cold)
    /// into the live centre, and gathers uncovered embeddings into `waiting`
    /// without incrementing `events`, double-counting already-covered unit
    /// wins, or touching any links.
    pub(super) fn warm_place(&mut self, embeddings: &[&[f32]], provisional: &mut Provisional) {
        let admitted: Vec<Admitted> = embeddings
            .iter()
            .map(|embedding| provisional.recent.admit(embedding, fingerprint(embedding)))
            .collect();
        let cold_centre = self.centre.count < super::super::provisional::PUBLISH_AFTER as u64;
        for (&embedding, admitted) in embeddings.iter().zip(&admitted) {
            let placed = self.centre.place(embedding);
            let covered = !placed.iter().all(|&value| value == 0.0)
                && self
                    .units
                    .likeliest(&placed)
                    .is_some_and(|(_, rho)| rho >= self.config.rho_birth);
            if admitted.new && (cold_centre || !covered) {
                self.centre.observe(embedding);
                provisional.centre.observe(embedding, admitted.print);
            }
        }
        for (&embedding, admitted) in embeddings.iter().zip(&admitted) {
            let placed = self.centre.place(embedding);
            if placed.iter().all(|&value| value == 0.0) {
                continue;
            }
            let covered = self
                .units
                .likeliest(&placed)
                .is_some_and(|(_, rho)| rho >= self.config.rho_birth);
            if !covered {
                self.gather(embedding, &placed, admitted.print, provisional);
            }
        }
    }
}

impl Core {
    /// One checked event; what it moves is recorded in `provisional`. The
    /// input and its used items are related through their near codes
    /// (`near_code_of`); everything else reads the covered codes.
    pub(super) fn absorb(&mut self, event: &Event, provisional: &mut Provisional) {
        self.events += 1;
        self.place_all(event, provisional);
        let sequence: Vec<Code> = event
            .context
            .iter()
            .map(|item| self.code_of(item))
            .collect();
        let input = self.code_of(event.input);
        let each_used: Vec<Code> = (event.used.iter()).map(|item| self.code_of(item)).collect();
        let used = merge_codes(&each_used);
        let near_input = self.near_code_of(event.input).0;
        let near_used: Vec<Code> = (event.used.iter())
            .map(|item| self.near_code_of(item).0)
            .collect();
        let apart = self.apart(event, &near_used);
        let trace = self.trace(&sequence);
        let rule = self.rule();
        let unconditional = vec![(super::links::NO_CONTEXT, 1.0)];
        self.links.relate(&unconditional, &near_input, &apart, rule);
        if trace != unconditional {
            self.links.relate(&trace, &near_input, &apart, rule);
        }
        if self.config.event_gravity > 0.0 {
            let codes: Vec<&Code> = sequence.iter().chain([&input]).chain(&each_used).collect();
            let event_rule = Rule {
                rate: self.config.event_gravity,
                ..rule
            };
            self.links.affine(&codes, event_rule);
        }
        let spread = self.config.spread > 0.0;
        for code in sequence.iter().chain([&input, &used]) {
            if spread {
                self.links.attract(code, rule);
            }
            self.units.fired(code, self.events);
        }
    }
}

impl Core {
    /// The codes of the used items other than the input itself again (an
    /// item within `SAME_INPUT` of the input's direction is the input).
    fn apart(&self, event: &Event, each_used: &[Code]) -> Vec<Code> {
        let used = event.used.iter().zip(each_used);
        let others =
            used.filter(|(item, code)| !code.is_empty() && dot(item, event.input) < SAME_INPUT);
        others.map(|(_, code)| code.clone()).collect()
    }
}

impl Core {
    /// The unit `placed` is most like wins it when the likeness reaches
    /// `rho_birth`, unless `print` already moved it since it was last
    /// published (then nothing happens and this returns false); otherwise
    /// `input` waits for a birth (`super::gather`), and this says whether a
    /// unit was born. A unit founded or moved has moved with `print`.
    fn cover(
        &mut self,
        input: &[f32],
        placed: &[f32],
        print: u64,
        provisional: &mut Provisional,
    ) -> bool {
        let likeliest = self.units.likeliest(placed);
        let covered = likeliest.filter(|&(_, rho)| rho >= self.config.rho_birth);
        if let Some((winner, _)) = covered {
            return self.win(winner, placed, print, provisional);
        }
        self.gather(input, placed, print, provisional)
    }

    /// `winner` wins `placed` unless `print` already moved it since it was
    /// last published.
    fn win(
        &mut self,
        winner: u32,
        placed: &[f32],
        print: u64,
        provisional: &mut Provisional,
    ) -> bool {
        if provisional.holds(winner, print) {
            return false;
        }
        let moved = (self.units).win_moving(winner, placed, self.events, WIN_RATE_FLOOR);
        provisional.won(winner, print, moved);
        true
    }
}

impl Core {
    /// Gravity: the two strongest units of `placed`'s code pull together by
    /// `gravity * w1 * w2 * closeness^2` (closeness = their centres' cosine,
    /// floored at zero), so near units attract hard and distant ones barely;
    /// once their centres pass `merge_above` they merge. The pull saturates
    /// with each unit's `pull_budget`, so replaying the same events cannot
    /// keep pulling until everything that co-fires has merged. A pull
    /// credits each unit with the other's shares in proportion to its rate.
    fn gravitate(&mut self, placed: &[f32], provisional: &mut Provisional) {
        let mut code =
            self.units
                .covered_code(placed, self.config.code_width, self.config.rho_birth);
        code.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let [(first, w1), (second, w2), ..] = code[..] else {
            return;
        };
        let closeness =
            |units: &super::units::Units| cosine(units.centre(first), units.centre(second));
        let near = closeness(&self.units).max(0.0);
        let rate = self.config.gravity * w1 * w2 * near * near;
        let budget = self.config.pull_budget;
        let moves = self.units.pull(first, second, rate, budget);
        provisional.pulled(first, second, moves);
        if closeness(&self.units) > self.config.merge_above {
            let (keep, gone) = self.units.survivor(first, second);
            let step = self.units.merge(keep, gone);
            self.links.merge_unit(keep, gone, self.config.fan_out);
            provisional.merged(keep, gone, step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::activate::RHO_NEAR;
    use super::super::links::NO_CONTEXT;
    use super::super::GrownConfig;
    use super::*;

    #[test]
    fn an_uncovered_secondary_unit_is_not_pulled_or_credited() {
        let mut core = Core::new(GrownConfig::for_dimensions(2), 7);
        let input = [1.0, 0.0];
        core.units.birth_of(&input, 4, 0, (8, 0));
        core.units.birth_of(&[0.2, 0.96f32.sqrt()], 4, 0, (8, 0));
        assert_eq!(
            core.units.code(&input, 8).len(),
            2,
            "both have positive cosine"
        );
        let before = core.units.clone();
        let mut provisional = Provisional::default();
        let credits = provisional.clone();
        core.gravitate(&input, &mut provisional);
        assert_eq!(
            core.units, before,
            "uncovered secondary cannot pull either unit"
        );
        assert_eq!(provisional, credits, "no borrowed publication credit");
    }

    /// Units on the first and third axes, each resting on one input (a cue's
    /// likeness to one is its cosine), and a centre at zero that has seen so
    /// much that one more event does not move it noticeably.
    fn two_units() -> Core {
        let mut core = Core::new(GrownConfig::for_dimensions(4), 7);
        core.centre.count = 1_000_000;
        core.units.birth_of(&[1.0, 0.0, 0.0, 0.0], 1, 0, (8, 0));
        core.units.birth_of(&[0.0, 0.0, 1.0, 0.0], 1, 0, (8, 0));
        core
    }

    /// A unit input at `cosine` to the first axis, orthogonal to the third.
    fn input_at(cosine: f32) -> [f32; 4] {
        [cosine, 0.0, 0.0, (1.0 - cosine * cosine).sqrt()]
    }

    /// `input`, which no unit covers, arrives with a member of the second unit.
    fn teach(core: &mut Core, input: &[f32]) {
        assert!(core.code_of(input).is_empty(), "no unit covers the input");
        let used = [0.0, 0.0, 1.0, 0.0];
        let event = Event {
            input,
            context: &[],
            used: &[used.as_slice()],
        };
        core.absorb(&event, &mut Provisional::default());
    }

    #[test]
    fn an_uncovered_input_near_a_unit_teaches_both_ways_through_it() {
        let mut core = two_units();
        teach(&mut core, &input_at(0.3));
        let leads = |key: (u32, u32), to: u32| {
            let row = core
                .links
                .feed_forward
                .get(&key)
                .map_or(&[][..], |feed| feed.weights.as_slice());
            row.iter().any(|&(unit, weight)| unit == to && weight > 0.0)
        };
        assert!(leads((NO_CONTEXT, 0), 1), "the near unit leads to the used");
        assert!(leads((NO_CONTEXT, 1), 0), "the used leads to the near unit");
    }

    #[test]
    fn an_input_near_no_unit_teaches_nothing() {
        let mut core = two_units();
        let input = input_at(0.05);
        let placed = core.centre.place(&input);
        assert!(core.units.covered_code(&placed, 4, RHO_NEAR).is_empty());
        teach(&mut core, &input);
        assert_eq!(core.links.entries(), 0, "no connection is learned");
    }
}
