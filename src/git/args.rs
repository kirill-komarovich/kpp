pub struct Args<'a>(pub &'a [String]);

impl<'a> Args<'a> {
    fn options(&self) -> impl Iterator<Item = &'a str> {
        self.0
            .iter()
            .map(String::as_str)
            .take_while(|a| *a != "--")
            .filter(|a| a.starts_with('-') && *a != "-")
    }

    /// Git takes any unambiguous prefix of a long option.
    pub fn long(&self, name: &str) -> bool {
        self.options().any(|a| {
            let a = a.split_once('=').map_or(a, |(option, _)| option);
            a == name || (a.len() >= 4 && name.starts_with(a))
        })
    }

    pub fn exactly(&self, name: &str) -> bool {
        self.options().any(|a| a == name)
    }

    pub fn short(&self, letter: char, valued: &str) -> bool {
        self.options()
            .filter(|a| !a.starts_with("--"))
            .any(|a| a[1..].chars().find(|c| *c == letter || valued.contains(*c)) == Some(letter))
    }

    pub fn value_of(&self, names: &[&str]) -> Option<&'a str> {
        let at = self.0.iter().position(|a| names.contains(&a.as_str()))?;
        self.0.get(at + 1).map(String::as_str)
    }

    pub fn positionals(&self, valued: &[&str]) -> Vec<&'a str> {
        let mut found = vec![];
        let mut args = self.0.iter().map(String::as_str);
        while let Some(arg) = args.next() {
            if arg == "--" {
                found.extend(args);
                break;
            }
            if valued.contains(&arg) {
                args.next();
            } else if !arg.starts_with('-') || arg == "-" {
                found.push(arg);
            }
        }
        found
    }
}
