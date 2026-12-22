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

#[derive(Debug, Default)]
pub struct Verdict {
    findings: Vec<(Decision, String)>,
}

impl Verdict {
    pub fn asking(reason: impl Into<String>) -> Self {
        let mut verdict = Self::default();
        verdict.add(Decision::Ask, reason);
        verdict
    }

    pub fn add(&mut self, decision: Decision, reason: impl Into<String>) {
        let finding = (decision, reason.into());
        if !self.findings.contains(&finding) {
            self.findings.push(finding);
        }
    }

    pub fn is_pass(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn result(&self) -> Option<(Decision, String)> {
        let has_deny = self.findings.iter().any(|(d, _)| *d == Decision::Deny);
        let decision = if has_deny {
            Decision::Deny
        } else {
            Decision::Ask
        };
        let reasons: Vec<&str> = self
            .findings
            .iter()
            .filter(|(d, _)| *d == decision)
            .map(|(_, reason)| reason.as_str())
            .collect();
        (!reasons.is_empty()).then(|| (decision, reasons.join("; ")))
    }
}
