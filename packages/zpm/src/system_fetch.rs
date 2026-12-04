use zpm_config::{Configuration, SystemFetch};
use zpm_utils::{Requirements, SystemSet};

/// Decides which of the packages restricted to some systems (through their
/// `os`, `cpu`, and `libc` fields) an install downloads, following the
/// `systemFetch` and `systemSet` settings. The others are only mocked; the
/// lockfile then keeps whatever checksum it recorded for them.
///
/// The packages of the current system are always downloaded, since they're
/// the ones the install links.
pub struct SystemFetchPolicy {
    current: Vec<SystemSet>,
    supported: Vec<SystemSet>,
    mode: SystemFetch,
}

impl SystemFetchPolicy {
    pub fn new(mode: SystemFetch, supported: Vec<SystemSet>) -> Self {
        Self {
            current: vec![SystemSet::from_current()],
            supported,
            mode,
        }
    }

    pub fn from_config(config: &Configuration) -> Self {
        Self::new(config.settings.system_fetch.value, config.settings.system_sets())
    }

    /// Whether the package is meant for the system Yarn runs on, in which
    /// case the install links it. The packages of the other systems are at
    /// most downloaded, for the lockfile to record their checksums.
    pub fn is_for_current_system(&self, requirements: &Requirements) -> bool {
        requirements.validate_any(&self.current)
    }

    /// Whether the install downloads the package. `has_lockfile_checksum`
    /// tells whether the lockfile already records its checksum, which
    /// `eager-lockfile` downloads the package to check, and which
    /// `lazy-lockfile` doesn't need to download the package for.
    pub fn should_fetch(&self, requirements: &Requirements, has_lockfile_checksum: bool) -> bool {
        if self.is_for_current_system(requirements) {
            return true;
        }

        match self.mode {
            SystemFetch::Eager
                => requirements.validate_any(&self.supported),

            SystemFetch::EagerLockfile
                => has_lockfile_checksum,

            SystemFetch::LazyLockfile
                => !has_lockfile_checksum && requirements.validate_any(&self.supported),

            SystemFetch::Lazy
                => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use zpm_utils::{Cpu, Libc, Os, System};

    use super::*;

    /// A system the tests can be sure Yarn doesn't run on
    fn other_system() -> System {
        System::new(Some(Cpu::Other("riscv64".to_string())), Some(Os::Other("aix".to_string())), None)
    }

    fn other_system_set() -> SystemSet {
        SystemSet {
            arch: Some(vec![Cpu::Other("riscv64".to_string())]),
            os: Some(vec![Os::Other("aix".to_string())]),
            libc: Some(vec![]),
        }
    }

    fn unsupported_system() -> System {
        System::new(Some(Cpu::Other("mips".to_string())), Some(Os::Other("haiku".to_string())), Some(Libc::Musl))
    }

    #[test]
    fn it_should_always_fetch_the_packages_of_the_current_system() {
        let current
            = System::current().to_requirements();

        for mode in [SystemFetch::Eager, SystemFetch::EagerLockfile, SystemFetch::LazyLockfile, SystemFetch::Lazy] {
            let policy
                = SystemFetchPolicy::new(mode, vec![]);

            assert!(policy.should_fetch(&current, true), "{mode:?}");
            assert!(policy.should_fetch(&Requirements::default(), true), "{mode:?}");
        }
    }

    #[test]
    fn it_should_follow_the_mode_for_the_other_systems_of_the_project() {
        let other
            = other_system().to_requirements();

        let policy = |mode| SystemFetchPolicy::new(mode, vec![other_system_set()]);

        assert!(policy(SystemFetch::Eager).should_fetch(&other, true));
        assert!(policy(SystemFetch::Eager).should_fetch(&other, false));

        assert!(policy(SystemFetch::EagerLockfile).should_fetch(&other, true));
        assert!(!policy(SystemFetch::EagerLockfile).should_fetch(&other, false));

        assert!(!policy(SystemFetch::LazyLockfile).should_fetch(&other, true));
        assert!(policy(SystemFetch::LazyLockfile).should_fetch(&other, false));

        assert!(!policy(SystemFetch::Lazy).should_fetch(&other, true));
        assert!(!policy(SystemFetch::Lazy).should_fetch(&other, false));
    }

    #[test]
    fn it_should_only_fetch_the_packages_of_systems_outside_of_the_project_to_check_their_checksum() {
        let unsupported
            = unsupported_system().to_requirements();

        let policy = |mode| SystemFetchPolicy::new(mode, vec![other_system_set()]);

        assert!(policy(SystemFetch::EagerLockfile).should_fetch(&unsupported, true));
        assert!(!policy(SystemFetch::EagerLockfile).should_fetch(&unsupported, false));

        for mode in [SystemFetch::Eager, SystemFetch::LazyLockfile, SystemFetch::Lazy] {
            assert!(!policy(mode).should_fetch(&unsupported, true), "{mode:?}");
            assert!(!policy(mode).should_fetch(&unsupported, false), "{mode:?}");
        }
    }
}
