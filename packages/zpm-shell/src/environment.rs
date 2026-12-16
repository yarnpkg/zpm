use std::collections::BTreeMap;

/// The environment variables of a shell. Their names are case-insensitive on
/// Windows, like the ones of the system.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    // Normalized name -> (name as first set, value)
    entries: BTreeMap<String, (String, String)>,
}

impl Environment {
    pub fn new() -> Self {
        Self::default()
    }

    /// The environment of the current process. Variables that aren't valid
    /// UTF-8 are converted lossily.
    pub fn from_process() -> Self {
        std::env::vars_os()
            .map(|(name, value)| (name.to_string_lossy().into_owned(), value.to_string_lossy().into_owned()))
            .collect()
    }

    #[cfg(windows)]
    fn normalize(name: &str) -> String {
        name.to_uppercase()
    }

    #[cfg(not(windows))]
    fn normalize(name: &str) -> String {
        name.to_string()
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.entries.get(&Self::normalize(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(&Self::normalize(name))
    }

    pub fn set(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let name
            = name.into();
        let value
            = value.into();

        match self.entries.entry(Self::normalize(&name)) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.get_mut().1 = value;
            },

            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert((name, value));
            },
        }
    }

    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.entries.remove(&Self::normalize(name))
            .map(|(_, value)| value)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.values()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<K: Into<String>, V: Into<String>> FromIterator<(K, V)> for Environment {
    fn from_iter<T: IntoIterator<Item = (K, V)>>(iter: T) -> Self {
        let mut environment
            = Environment::new();

        for (name, value) in iter {
            environment.set(name, value);
        }

        environment
    }
}

impl<K: Into<String>, V: Into<String>> Extend<(K, V)> for Environment {
    fn extend<T: IntoIterator<Item = (K, V)>>(&mut self, iter: T) {
        for (name, value) in iter {
            self.set(name, value);
        }
    }
}
