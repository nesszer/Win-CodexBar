//! Count-only diagnostics for stored process environments (upstream 0.70.0, #4106).
//!
//! A process environment carries API keys, tokens and cookies. When a struct that stores one
//! derives `Debug`, `{:?}`, `dbg!`, a `tracing` field capture or an `assert_eq!` failure prints
//! every value. [`ProcessEnvironment`] keeps the original values for the child process and
//! renders only how many entries it holds.
//!
//! Every stored environment uses the wrapper. The `storage_guard` test scans the shipped Rust
//! sources and fails when an environment-named field holds a plain string map or string pair
//! list.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fmt;
use std::ops::{Deref, DerefMut};

/// This process's environment variables, without those whose name or value is
/// not valid Unicode. `std::env::vars()` panics on such a variable.
pub fn unicode_vars() -> impl Iterator<Item = (String, String)> {
    unicode_entries(std::env::vars_os())
}

fn unicode_entries(
    entries: impl Iterator<Item = (OsString, OsString)>,
) -> impl Iterator<Item = (String, String)> {
    entries.filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
}

/// A stored process environment whose `Debug` output is `ProcessEnvironment(N entries; redacted)`.
///
/// Explicit access (deref, iteration, `get`, `insert`) still returns the original values for
/// subprocess use, so never log what it returns. Wrapping an `Option` keeps `None` distinct from
/// an empty map, and equality compares the original contents.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProcessEnvironment<T>(T);

impl<T> ProcessEnvironment<T> {
    /// Wraps an environment for storage.
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// Returns the original environment, for handing to a child process.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for ProcessEnvironment<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T> Deref for ProcessEnvironment<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for ProcessEnvironment<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: EnvironmentEntries> fmt::Debug for ProcessEnvironment<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ProcessEnvironment({} entries; redacted)",
            self.0.environment_entries()
        )
    }
}

impl<T: IntoIterator> IntoIterator for ProcessEnvironment<T> {
    type Item = T::Item;
    type IntoIter = T::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a ProcessEnvironment<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        (&self.0).into_iter()
    }
}

/// The entry count of a stored environment, the only detail [`ProcessEnvironment`] renders.
pub trait EnvironmentEntries {
    /// Number of variables held; an absent environment counts as zero.
    fn environment_entries(&self) -> usize;
}

impl<K, V, S> EnvironmentEntries for HashMap<K, V, S> {
    fn environment_entries(&self) -> usize {
        self.len()
    }
}

impl<K, V> EnvironmentEntries for BTreeMap<K, V> {
    fn environment_entries(&self) -> usize {
        self.len()
    }
}

impl<K, V> EnvironmentEntries for Vec<(K, V)> {
    fn environment_entries(&self) -> usize {
        self.len()
    }
}

impl<T: EnvironmentEntries> EnvironmentEntries for Option<T> {
    fn environment_entries(&self) -> usize {
        self.as_ref()
            .map_or(0, EnvironmentEntries::environment_entries)
    }
}

#[cfg(test)]
mod storage_guard;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;
    use std::ffi::OsString;

    /// Marker prefixes guarantee a generated key or value can never collide
    /// with the redacted rendering `ProcessEnvironment(N entries; redacted)`,
    /// so `output.contains(...)` only fires when the entry actually leaked.
    const KEY_TAG: &str = "__propkey_";
    const VALUE_TAG: &str = "__propval_";

    /// Secret-looking variable names, mixed with tagged random keys. None of
    /// these appear in the redacted rendering.
    const SECRET_KEYS: &[&str] = &[
        "TOKEN",
        "SECRET",
        "API_KEY",
        "PASSWORD",
        "AWS_SECRET_ACCESS_KEY",
        "SESSION_COOKIE",
    ];

    /// Secret-looking values, mixed with tagged random values and the empty
    /// value. None of these appear in the redacted rendering.
    const SECRET_VALUES: &[&str] = &[
        "s3cr3t-value-9f8e7d",
        "Bearer abc.def.ghi",
        "plain-but-longer-secret-0123456789",
    ];

    fn env_key_strategy() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => string_regex("[A-Za-z0-9_]{1,24}")
                .expect("valid key regex")
                .prop_map(|suffix| format!("{KEY_TAG}{suffix}")),
            2 => proptest::sample::select(
                SECRET_KEYS.iter().map(ToString::to_string).collect::<Vec<_>>()
            ),
        ]
    }

    fn env_value_strategy() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => string_regex("[ -~]{0,48}")
                .expect("valid value regex")
                .prop_map(|suffix| format!("{VALUE_TAG}{suffix}")),
            1 => Just(String::new()),
            1 => proptest::sample::select(
                SECRET_VALUES.iter().map(ToString::to_string).collect::<Vec<_>>()
            ),
        ]
    }

    fn env_map_strategy() -> impl Strategy<Value = HashMap<String, String>> {
        proptest::collection::hash_map(env_key_strategy(), env_value_strategy(), 0..24usize)
    }

    /// `(entry count, {:?} output, {:#?} output)` of a wrapped environment.
    fn redacted_rendering<T: EnvironmentEntries>(inner: T) -> (usize, String, String) {
        let count = inner.environment_entries();
        let environment = ProcessEnvironment::new(inner);
        (
            count,
            format!("{environment:?}"),
            format!("{environment:#?}"),
        )
    }

    /// A struct that stores an environment and derives `Debug`, the pattern
    /// the redaction exists for.
    #[derive(Debug)]
    struct DiagnosticSnapshot {
        environment: ProcessEnvironment<HashMap<String, String>>,
    }

    proptest! {
        /// B165 (0.70.0, #722): "Privacy: redact stored process environments
        /// shown in diagnostics". `{:?}` and `{:#?}` of a struct storing an
        /// environment must never contain a key or value it holds. Before the
        /// fix the field was a plain map whose derived `Debug` printed
        /// everything.
        #[test]
        fn stored_environment_debug_never_renders_entries(
            entries in env_map_strategy()
        ) {
            let snapshot = DiagnosticSnapshot {
                environment: ProcessEnvironment::new(entries),
            };
            for output in [format!("{snapshot:?}"), format!("{snapshot:#?}")] {
                for (key, value) in snapshot.environment.iter() {
                    prop_assert!(
                        !output.contains(key.as_str()),
                        "key {:?} leaked into {:?}",
                        key,
                        output
                    );
                    if !value.is_empty() {
                        prop_assert!(
                            !output.contains(value.as_str()),
                            "value {:?} leaked into {:?}",
                            value,
                            output
                        );
                    }
                }
            }
        }

        /// B165 (0.70.0, #722): every supported container shape — HashMap,
        /// BTreeMap, string and OsString pair lists, and Option — renders
        /// exactly `ProcessEnvironment(N entries; redacted)`, so a regression
        /// that prints contents (or the wrong count) fails.
        #[test]
        fn every_container_kind_renders_only_the_entry_count(
            (map_entries, ordered_entries, pair_entries, optional_entries, os_pair_entries) in (
                env_map_strategy(),
                proptest::collection::btree_map(
                    env_key_strategy(),
                    env_value_strategy(),
                    0..24usize,
                ),
                proptest::collection::vec(
                    (env_key_strategy(), env_value_strategy()),
                    0..24usize,
                ),
                proptest::option::of(env_map_strategy()),
                proptest::collection::vec(
                    (env_key_strategy(), env_value_strategy())
                        .prop_map(|(key, value)| (OsString::from(key), OsString::from(value))),
                    0..24usize,
                ),
            )
        ) {
            let cases = [
                ("HashMap", redacted_rendering(map_entries)),
                ("BTreeMap", redacted_rendering(ordered_entries)),
                ("pair list", redacted_rendering(pair_entries)),
                ("Option", redacted_rendering(optional_entries)),
                ("OsString pairs", redacted_rendering(os_pair_entries)),
            ];
            for (name, (count, debug, debug_alt)) in cases {
                let expected = format!("ProcessEnvironment({count} entries; redacted)");
                prop_assert_eq!(debug.as_str(), expected.as_str(), "{} Debug", name);
                prop_assert_eq!(
                    debug_alt.as_str(),
                    expected.as_str(),
                    "{} Debug alternate",
                    name
                );
            }
        }
    }
}
