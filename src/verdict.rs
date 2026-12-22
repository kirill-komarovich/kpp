use std::sync::Arc;

use crate::spot::Spot;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decision {
    Ask,
    Deny,
}

impl Decision {
    pub fn word(self) -> &'static str {
        match self {
            Decision::Ask => "ask",
            Decision::Deny => "deny",
        }
    }
}

#[derive(Debug)]
struct Finding {
    decision: Decision,
    reason: String,
    spots: Vec<Spot>,
}

impl Finding {
    fn point_at(&mut self, spot: Spot) {
        let same = |s: &&mut Spot| Arc::ptr_eq(&s.source, &spot.source);
        match self.spots.iter_mut().find(same) {
            Some(known) => known.marks.extend(spot.marks),
            None => self.spots.push(spot),
        }
    }
}

#[derive(Debug, Default)]
pub struct Verdict {
    findings: Vec<Finding>,
}

impl Verdict {
    pub fn asking(reason: impl Into<String>) -> Self {
        let mut verdict = Self::default();
        verdict.add(Decision::Ask, reason, None);
        verdict
    }

    pub fn add(&mut self, decision: Decision, reason: impl Into<String>, spot: Option<Spot>) {
        let reason = reason.into();
        let known = |f: &Finding| f.decision == decision && f.reason == reason;
        let at = self.findings.iter().position(known).unwrap_or_else(|| {
            self.findings.push(Finding {
                decision,
                reason,
                spots: vec![],
            });
            self.findings.len() - 1
        });
        if let Some(spot) = spot {
            self.findings[at].point_at(spot);
        }
    }

    pub fn is_pass(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn result(&self) -> Option<(Decision, String)> {
        let has_deny = self.findings.iter().any(|f| f.decision == Decision::Deny);
        let decision = if has_deny {
            Decision::Deny
        } else {
            Decision::Ask
        };
        let mut excerpts = false;
        let mut reasons = vec![];
        for finding in self.findings.iter().filter(|f| f.decision == decision) {
            let mut reason = finding.reason.clone();
            if decision == Decision::Ask {
                for excerpt in finding.spots.iter().filter_map(Spot::excerpt) {
                    reason.push('\n');
                    reason.push_str(&excerpt);
                    excerpts = true;
                }
            }
            reasons.push(reason);
        }
        let separator = if excerpts { "\n" } else { "; " };
        (!reasons.is_empty()).then(|| (decision, reasons.join(separator)))
    }
}
