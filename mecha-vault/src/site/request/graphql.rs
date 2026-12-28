//! Recognise a document made of queries and fragments. Only a definition
//! starts an operation. A field, an argument, a comment or a quoted example
//! can say "mutation" without starting one. Unknown syntax gets no grant.

pub(super) fn queries(text: &str) -> bool {
    let mut parser = Parser(text);
    parser.document().is_some()
}

struct Parser<'a>(&'a str);

impl<'a> Parser<'a> {
    fn space(&mut self) {
        loop {
            self.0 = self
                .0
                .trim_start_matches([' ', '\t', '\r', '\n', ',', '\u{feff}']);
            if !self.0.starts_with('#') {
                return;
            }
            self.0 = self.0.trim_start_matches(|c| c != '\n' && c != '\r');
        }
    }

    fn eat(&mut self, token: &str) -> bool {
        self.space();
        if let Some(rest) = self.0.strip_prefix(token) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    fn name(&mut self) -> Option<&'a str> {
        self.space();
        let first = self.0.as_bytes().first()?;
        if !first.is_ascii_alphabetic() && *first != b'_' {
            return None;
        }
        let rest = self
            .0
            .trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let word = &self.0[..self.0.len() - rest.len()];
        self.0 = rest;
        Some(word)
    }

    fn document(&mut self) -> Option<()> {
        let mut query = false;
        self.space();
        while !self.0.is_empty() {
            match self.name() {
                Some("query") => {
                    query = true;
                    self.name();
                    if self.eat("(") {
                        loop {
                            self.eat("$").then_some(())?;
                            self.name()?;
                            self.eat(":").then_some(())?;
                            let mut lists = 0;
                            while self.eat("[") {
                                lists += 1;
                            }
                            self.name()?;
                            self.eat("!");
                            for _ in 0..lists {
                                self.eat("]").then_some(())?;
                                self.eat("!");
                            }
                            if self.eat("=") {
                                self.value(32)?;
                            }
                            self.directives(32)?;
                            if self.eat(")") {
                                break;
                            }
                        }
                    }
                    self.directives(32)?;
                }
                Some("fragment") => {
                    self.name()?;
                    (self.name()? == "on").then_some(())?;
                    self.name()?;
                    self.directives(32)?;
                }
                None => query = true,
                _ => return None,
            }
            self.selection(32)?;
            self.space();
        }
        query.then_some(())
    }

    fn selection(&mut self, depth: usize) -> Option<()> {
        let left = depth.checked_sub(1)?;
        self.eat("{").then_some(())?;
        loop {
            if self.eat("...") {
                let spread = self.name();
                if spread == Some("on") {
                    self.name()?;
                }
                self.directives(left)?;
                if matches!(spread, None | Some("on")) {
                    self.selection(left)?;
                }
            } else {
                self.name()?;
                if self.eat(":") {
                    self.name()?;
                }
                self.arguments(left)?;
                self.directives(left)?;
                if self.0.starts_with('{') {
                    self.selection(left)?;
                }
            }
            if self.eat("}") {
                return Some(());
            }
        }
    }

    fn directives(&mut self, left: usize) -> Option<()> {
        while self.eat("@") {
            self.name()?;
            self.arguments(left)?;
        }
        Some(())
    }

    fn arguments(&mut self, left: usize) -> Option<()> {
        if self.eat("(") {
            loop {
                self.name()?;
                self.eat(":").then_some(())?;
                self.value(left)?;
                if self.eat(")") {
                    break;
                }
            }
        }
        Some(())
    }

    fn value(&mut self, depth: usize) -> Option<()> {
        let left = depth.checked_sub(1)?;
        if self.eat("$") {
            self.name()?;
        } else if self.eat("{") {
            while !self.eat("}") {
                self.name()?;
                self.eat(":").then_some(())?;
                self.value(left)?;
            }
        } else if self.eat("[") {
            while !self.eat("]") {
                self.value(left)?;
            }
        } else if self.eat("\"\"\"") {
            loop {
                let at = self.0.find("\"\"\"")?;
                let escaped = self.0[..at].ends_with('\\');
                self.0 = &self.0[at + 3..];
                if !escaped {
                    break;
                }
            }
        } else if self.0.starts_with('"') {
            let mut strings = serde_json::Deserializer::from_str(self.0).into_iter::<String>();
            strings.next()?.ok()?;
            self.0 = &self.0[strings.byte_offset()..];
        } else if self.name().is_none() {
            let rest = self
                .0
                .trim_start_matches(|c: char| c.is_ascii_digit() || "-+.eE".contains(c));
            serde_json::from_str::<serde_json::Number>(&self.0[..self.0.len() - rest.len()])
                .ok()?;
            self.0 = rest;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_must_read() {
        let query = r#"# mutation
        query A($x: [Int!]! = [1]) { mutation(note:"} subscription {", x:$x) }
        fragment F on Item { subscription }
        query B { ...F a(text:"""mutation { }""") }"#;
        assert!(queries(query));
        assert!(queries("{ orders { id } }"));
        for bad in [
            "mutation M { save }",
            "subscription { item }",
            "query X",
            "???",
            "{",
            "{}",
            "fragment F on A { a }",
            "{ f(x:\"oops) }",
        ] {
            assert!(!queries(bad), "{bad}");
        }
        for bad in ["mutation", "subscription"] {
            assert!(!queries(&format!("{query}\n# ignored\r{bad} M {{ save }}")));
        }
    }
}
