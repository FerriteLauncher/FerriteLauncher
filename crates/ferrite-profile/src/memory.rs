//! How much memory the game gets: what the profile says, what all
//! profiles share, and how that fits the computer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{MEMORY_RANGE_MB, Profile, ProfileError};

/// Settings for every profile that has none of its own, kept by
/// [`crate::store::ProfileStore::defaults`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDefaults {
    /// Maximum heap in MiB; Java decides when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl ProfileDefaults {
    pub fn validate(&self) -> Result<(), ProfileError> {
        match self.max_memory_mb {
            Some(mb) if !in_range(mb) => Err(ProfileError::MemoryOutOfRange { what: "memory" }),
            _ => Ok(()),
        }
    }
}

fn in_range(mb: u32) -> bool {
    (MEMORY_RANGE_MB.0..=MEMORY_RANGE_MB.1).contains(&mb)
}

/// Who says how much memory a profile's game may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapSource {
    /// The profile has an amount of its own.
    Profile,
    /// The default for all profiles.
    Shared,
    /// The profile's extra Java arguments, such as `-Xmx6G`.
    Arguments,
    /// Nobody: Java takes a share of the computer's memory.
    Java,
}

/// The heap sizes that a launch passes to Java.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heap {
    pub max_mb: Option<u32>,
    pub min_mb: Option<u32>,
    pub source: HeapSource,
}

impl Profile {
    /// The heap sizes this profile starts with when `shared` is the default
    /// for all profiles.
    ///
    /// A profile whose own Java arguments say something about the heap does
    /// not get the default: the two could contradict each other, and Java
    /// then does not start.
    pub fn heap(&self, shared: Option<u32>) -> Heap {
        let own = self.max_memory_mb;
        let has = |options: &[&str]| {
            let mut args = self.jvm_args.iter();
            args.any(|a| options.iter().any(|o| a.trim_start().starts_with(o)))
        };
        let source = if has(&["-Xmx", "-XX:MaxHeapSize="]) {
            HeapSource::Arguments
        } else if own.is_some() {
            HeapSource::Profile
        } else if has(&[
            "-Xms",
            "-XX:InitialHeapSize=",
            "-XX:MaxRAM",
            "-XX:MinRAM",
            "-XX:InitialRAM",
        ]) {
            HeapSource::Arguments
        } else if shared.is_some() {
            HeapSource::Shared
        } else {
            HeapSource::Java
        };
        let max_mb = match source {
            HeapSource::Shared => shared,
            _ => own,
        };
        // Java refuses to start with more than it may ever use. The two
        // sizes of one profile are checked when it is saved.
        let most = max_mb.filter(|_| source == HeapSource::Shared);
        Heap {
            max_mb,
            min_mb: self
                .min_memory_mb
                .map(|min| most.map_or(min, |m| min.min(m))),
            source,
        }
    }
}

/// How an amount of memory for the game fits a computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Fine,
    /// Little is left for the system and other programs.
    Tight,
    /// The game uses more than its heap, so this can fill the computer's
    /// memory.
    TooMuch,
}

impl Fit {
    /// For `mb` on a computer with `computer_mb`.
    pub fn of(mb: u32, computer_mb: u32) -> Fit {
        if u64::from(mb) * 10 >= u64::from(computer_mb) * 9 {
            Fit::TooMuch
        } else if mb > most_that_fits(computer_mb) {
            Fit::Tight
        } else {
            Fit::Fine
        }
    }
}

/// The most of a computer's `computer_mb` that is good to give the game:
/// three quarters.
pub fn most_that_fits(computer_mb: u32) -> u32 {
    computer_mb / 4 * 3
}

/// About what Java lets the game use when nobody says how much: a quarter
/// of the computer's memory, of which it counts 128 GiB at most.
pub fn java_decides(computer_mb: u32) -> u32 {
    computer_mb.min(128 * 1024) / 4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(max: Option<u32>, min: Option<u32>, args: &[&str]) -> Profile {
        let mut p = Profile::new("p", "P", "1.21.1");
        p.max_memory_mb = max;
        p.min_memory_mb = min;
        p.jvm_args = args.iter().map(|a| (*a).to_owned()).collect();
        p
    }

    fn heap(max_mb: Option<u32>, min_mb: Option<u32>, source: HeapSource) -> Heap {
        Heap {
            max_mb,
            min_mb,
            source,
        }
    }

    #[test]
    fn a_profile_without_an_amount_follows_the_default() {
        let p = profile(None, None, &["-XX:+UseZGC"]);
        assert_eq!(p.heap(None), heap(None, None, HeapSource::Java));
        assert_eq!(
            p.heap(Some(6144)),
            heap(Some(6144), None, HeapSource::Shared)
        );
        let own = profile(Some(2048), Some(1024), &[]);
        assert_eq!(
            own.heap(Some(6144)),
            heap(Some(2048), Some(1024), HeapSource::Profile)
        );
    }

    #[test]
    fn the_first_heap_is_never_larger_than_the_default() {
        let p = profile(None, Some(8192), &[]);
        assert_eq!(p.heap(None), heap(None, Some(8192), HeapSource::Java));
        assert_eq!(
            p.heap(Some(4096)),
            heap(Some(4096), Some(4096), HeapSource::Shared)
        );
    }

    #[test]
    fn java_arguments_about_the_heap_keep_the_default_away() {
        for arg in ["-Xmx8G", "-Xms6G", "-XX:MaxRAMPercentage=50"] {
            let p = profile(None, None, &["-Dx=y", arg]);
            assert_eq!(
                p.heap(Some(4096)),
                heap(None, None, HeapSource::Arguments),
                "{arg}"
            );
        }
        // Both are passed on, and Java goes by the argument.
        let p = profile(Some(2048), None, &["-Xmx8G"]);
        assert_eq!(p.heap(None), heap(Some(2048), None, HeapSource::Arguments));
        // This one gives way to the amount.
        let p = profile(Some(2048), None, &["-XX:MaxRAMPercentage=50"]);
        assert_eq!(p.heap(None), heap(Some(2048), None, HeapSource::Profile));
    }

    #[test]
    fn what_fits_a_computer() {
        let gb = 1024;
        for (mb, fit) in [
            (4 * gb, Fit::Fine),
            (12 * gb, Fit::Fine),
            (12 * gb + 512, Fit::Tight),
            (14 * gb, Fit::Tight),
            (14 * gb + 512, Fit::TooMuch),
            (32 * gb, Fit::TooMuch),
        ] {
            assert_eq!(Fit::of(mb, 16 * gb), fit, "{mb}");
        }
        assert_eq!(java_decides(16 * gb), 4 * gb);
        assert_eq!(java_decides(256 * gb), 32 * gb);
    }

    #[test]
    fn defaults_keep_what_a_newer_launcher_wrote() {
        let text = r#"{"max_memory_mb":4096,"sound":"on"}"#;
        let d: ProfileDefaults = serde_json::from_str(text).unwrap();
        assert_eq!(serde_json::to_string(&d).unwrap(), text);
        d.validate().unwrap();
        let tiny = ProfileDefaults {
            max_memory_mb: Some(16),
            ..d
        };
        assert!(tiny.validate().is_err());
    }
}
