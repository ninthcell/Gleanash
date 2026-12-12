//! Contested epochs: what the desktop and the web
//! app do around [`gleanash_core::member::decide`], once, so they cannot
//! differ. The branch rule itself is the core's; nothing here changes which
//! branch a document set and a device's answers lead to.

use gleanash_core::member::{choose, decide, Answers, Card, Chain, Decision, EpochId, MemberId, Tree};
use std::collections::BTreeSet;

/// [`decide`], except that a device does not **move into** an epoch where it
/// would only stop and ask. Where the contest is below the device's epoch,
/// `decide` says to follow to the contested epoch; but every rekey from it has
/// closed its room, so a follower would sit there with an empty replica and
/// nobody to send the base. It stays where it is, shows the question, and
/// follows straight to the side its user picks.
pub fn decide_here(t: &Tree, me: &str, chain: &[Card], at: &EpochId, stay: &Answers) -> Decision {
    let d = decide(t, me, chain, at, stay);
    if let Decision::Follow { to, .. } = &d {
        let mut c = choose(t, me, chain, at, stay);
        if c.stop == "contested" && c.path.last() == Some(to) {
            if let Some(x) = c.contested.pop() {
                return Decision::Contested(x);
            }
        }
    }
    d
}

/// What a re-pair (§13.5) does with the device's answers, and the epoch to
/// decide from.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Repaired {
    /// They replace the stored ones: the sides on the way to the admitting
    /// member. Every older answer goes; one left over would take the device
    /// back to the side it answered before.
    pub answers: Answers,
    /// Decide from here: the device's epoch, or, when it is on another side
    /// of a contest than the admitting member, that contested epoch (so it
    /// leaves the side it is on: a branch otherwise wins over an admission).
    pub from: EpochId,
    /// Set when a contest lies on the way there: the admission's chain, to
    /// take as the device's own, so the walk starts where it was admitted
    /// (an admission below a barred rekey does not count by itself).
    pub chain: Option<Chain>,
}

/// The plan for a re-pair answered with an admission to `admitted`, for
/// member `me` in epoch `at`. None: the documents hold no valid admission of
/// it there (then the stored answers are only dropped).
pub fn repaired(t: &Tree, me: &str, at: &EpochId, admitted: &EpochId) -> Option<Repaired> {
    let admit = t.node(admitted).and_then(|_| t.admits.get(&admitted.id)).and_then(|a| a.get(me))?;
    let to = t.path_to(admitted);
    let held = t.path_to(at);
    let mut out = Repaired { answers: Answers::new(), from: at.clone(), chain: None };
    let mut left = false;
    for w in to.windows(2).filter(|w| t.contested(&w[0])) {
        out.answers.insert(w[0].id.clone(), w[1].id.clone());
        out.chain = Some(admit.member.clone());
        let other = held.iter().position(|e| *e == w[0]).and_then(|i| held.get(i + 1)).is_some_and(|n| *n != w[1]);
        if other && !left {
            out.from = w[0].clone();
            left = true;
        }
    }
    Some(out)
}

/// A removal intent (§13.6: its `targets`, and `by`, my rekey that applied
/// it) when the user takes a side of a contest that leads to `to`: the targets
/// `to` keeps although the intent was not applied on the way there. It was
/// meant on another side, and issued again here it would disconnect devices of
/// the chosen one (its issuer, even): the host drops such an intent and says
/// so. Empty: the intent stays.
pub fn overruled(t: &Tree, to: &EpochId, targets: &BTreeSet<MemberId>, by: Option<&str>) -> BTreeSet<MemberId> {
    if by.is_some_and(|r| t.path_to(to).iter().any(|e| e.id == r)) {
        return BTreeSet::new();
    }
    targets.iter().filter(|m| t.is_member(to, m)).cloned().collect()
}
