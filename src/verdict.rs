#[derive(Debug, Default)]
pub struct Verdict {
    denied: Vec<String>,
    gated: Vec<String>,
    asked: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    Pass,
    Ask(String),
    Deny(String),
}

impl Verdict {
    pub fn asking(what: impl Into<String>) -> Self {
        let mut verdict = Self::default();
        verdict.ask(what);
        verdict
    }

    pub fn deny(&mut self, why: impl Into<String>) {
        push_new(&mut self.denied, why.into());
    }

    pub fn ask(&mut self, what: impl Into<String>) {
        push_new(&mut self.asked, what.into());
    }

    pub fn gate(&mut self, what: impl Into<String>, allow_key: &str) {
        push_new(
            &mut self.gated,
            format!("{} (agent.allow {allow_key})", what.into()),
        );
    }

    pub fn is_pass(&self) -> bool {
        self.denied.is_empty() && self.gated.is_empty() && self.asked.is_empty()
    }

    pub fn merge(&mut self, other: Verdict) {
        other.denied.into_iter().for_each(|w| self.deny(w));
        other.asked.into_iter().for_each(|w| self.ask(w));
        other
            .gated
            .into_iter()
            .for_each(|w| push_new(&mut self.gated, w));
    }

    pub fn denials_as_asks(mut self) -> Self {
        for why in std::mem::take(&mut self.denied) {
            self.ask(why);
        }
        self
    }

    pub fn decision(&self) -> Decision {
        if !self.denied.is_empty() {
            return Decision::Deny(self.denied.join("; "));
        }
        let mut reasons = vec![];
        if !self.gated.is_empty() {
            reasons.push(format!(
                "{} needs approval. Allow per repo with git config agent.allow.",
                self.gated.join(", ")
            ));
        }
        if !self.asked.is_empty() {
            reasons.push(format!("{} needs approval.", self.asked.join("; ")));
        }
        if reasons.is_empty() {
            Decision::Pass
        } else {
            Decision::Ask(reasons.join(" "))
        }
    }
}

fn push_new(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}
