use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Provider {
    GitHubActions,
    GitLab,
    Unknown,
}

fn is_env_truthy<S: AsRef<str>>(value: Option<S>) -> bool {
    matches!(
        value.as_ref().map(AsRef::as_ref),
        Some(v) if !v.is_empty() && !v.eq_ignore_ascii_case("false") && v != "0"
    )
}

pub fn is_ci_with<S: AsRef<str>>(get_env: impl Fn(&str) -> Option<S>) -> Option<Provider> {
    if matches!(
        get_env("CI").as_ref().map(AsRef::as_ref),
        Some(v) if v.eq_ignore_ascii_case("false") || v == "0"
    ) {
        return None;
    }

    if is_env_truthy(get_env("GITHUB_ACTIONS")) {
        Some(Provider::GitHubActions)
    } else if is_env_truthy(get_env("GITLAB_CI")) {
        Some(Provider::GitLab)
    } else if is_env_truthy(get_env("CI"))
        || is_env_truthy(get_env("CONTINUOUS_INTEGRATION"))
        || is_env_truthy(get_env("BUILD_NUMBER"))
        || is_env_truthy(get_env("RUN_ID"))
        || is_env_truthy(get_env("TF_BUILD"))
        || is_env_truthy(get_env("JENKINS_URL"))
        || is_env_truthy(get_env("TEAMCITY_VERSION"))
        || is_env_truthy(get_env("CODEBUILD_BUILD_ARN"))
        || is_env_truthy(get_env("BITBUCKET_BUILD_NUMBER"))
        || is_env_truthy(get_env("CIRCLECI"))
        || is_env_truthy(get_env("TRAVIS"))
        || is_env_truthy(get_env("BUILDKITE"))
        || is_env_truthy(get_env("APPVEYOR"))
        || is_env_truthy(get_env("DRONE"))
    {
        Some(Provider::Unknown)
    } else {
        None
    }
}

pub fn is_ci() -> Option<Provider> {
    is_ci_with(|key| std::env::var(key).ok())
}

pub fn is_terminal() -> bool {
    !is_ci().is_some() && std::io::IsTerminal::is_terminal(&std::io::stdout())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Provider, is_ci_with};

    fn detect(env: &[(&str, &str)]) -> Option<Provider> {
        let map: BTreeMap<&str, &str> = env.iter().copied().collect();
        is_ci_with(|key| map.get(key).copied())
    }

    #[test]
    fn detects_known_providers_and_generic_ci() {
        assert_eq!(detect(&[]), None);
        assert_eq!(detect(&[("CI", "true")]), Some(Provider::Unknown));
        assert_eq!(detect(&[("CI", "1")]), Some(Provider::Unknown));
        assert_eq!(detect(&[("GITHUB_ACTIONS", "true")]), Some(Provider::GitHubActions));
        assert_eq!(detect(&[("CI", "true"), ("GITHUB_ACTIONS", "true")]), Some(Provider::GitHubActions));
        assert_eq!(detect(&[("GITLAB_CI", "true")]), Some(Provider::GitLab));
        assert_eq!(detect(&[("TF_BUILD", "True")]), Some(Provider::Unknown));
        assert_eq!(detect(&[("JENKINS_URL", "https://ci.example.com")]), Some(Provider::Unknown));
    }

    #[test]
    fn ignores_empty_and_falsy_ci_values() {
        assert_eq!(detect(&[("CI", "")]), None);
        assert_eq!(detect(&[("CI", "false")]), None);
        assert_eq!(detect(&[("CI", "FALSE")]), None);
        assert_eq!(detect(&[("CI", "0")]), None);
        assert_eq!(detect(&[("GITHUB_ACTIONS", "false")]), None);
        assert_eq!(detect(&[("GITHUB_ACTIONS", "")]), None);
        assert_eq!(detect(&[("CI", "false"), ("GITHUB_ACTIONS", "true")]), None);
        assert_eq!(detect(&[("CI", "0"), ("GITHUB_ACTIONS", "true")]), None);
    }
}
