//! Reading `--name value` flags off the command line.

/// The words after a subcommand, read as `--flag value` pairs.
#[derive(Debug)]
pub struct Flags {
    pairs: Vec<(String, String)>,
}

impl Flags {
    /// Parse `--name value` pairs. Anything else is an error naming it.
    pub fn parse(words: &[String]) -> Result<Flags, String> {
        let mut pairs = Vec::new();
        let mut it = words.iter();
        while let Some(word) = it.next() {
            let Some(name) = word.strip_prefix("--") else {
                return Err(format!("unexpected `{word}`"));
            };
            let value = it
                .next()
                .ok_or_else(|| format!("`--{name}` needs a value"))?;
            pairs.push((name.to_owned(), value.clone()));
        }
        Ok(Flags { pairs })
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn need(&self, name: &str) -> Result<&str, String> {
        self.get(name)
            .ok_or_else(|| format!("`--{name}` is required"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_take_values_and_name_what_is_wrong() {
        let words: Vec<String> = ["--server", "http://x", "--token-file", "t"]
            .map(String::from)
            .into();
        let flags = Flags::parse(&words).unwrap();
        assert_eq!(flags.need("server").unwrap(), "http://x");
        assert!(flags.need("other").unwrap_err().contains("--other"));
        assert!(Flags::parse(&["stray".into()]).is_err());
        assert!(Flags::parse(&["--alone".into()]).is_err());
    }
}
