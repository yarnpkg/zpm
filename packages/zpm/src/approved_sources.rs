//! The `approvedSources` setting lists the git repositories and tarball urls
//! that dependencies can be fetched from. Packages from these sources skip
//! the guarantees of the registry (published versions can't be rewritten),
//! so they're only allowed when the project opted into them.

use regex::Regex;
use zpm_config::Setting;
use zpm_git::GitSource;

use crate::error::Error;

fn glob_to_regex(glob: &str) -> String {
    let mut result = String::from("^");
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '*' && i + 1 < chars.len() && chars[i + 1] == '*' {
            result.push_str(".*");
            i += 2;
        } else if chars[i] == '*' {
            result.push_str("[^/]*");
            i += 1;
        } else if chars[i] == '?' {
            result.push_str("[^/]");
            i += 1;
        } else {
            if "\\^$.|+()[]{}".contains(chars[i]) {
                result.push('\\');
            }
            result.push(chars[i]);
            i += 1;
        }
    }

    result.push('$');
    result
}

fn matches_approved_source(url: &str, patterns: &[Setting<String>]) -> bool {
    patterns.iter().any(|pattern| {
        let regex_str = glob_to_regex(&pattern.value);
        Regex::new(&regex_str).map_or(false, |re| re.is_match(url))
    })
}

/// Fails unless the url (of a git repository or of a tarball) matches one of
/// the `approvedSources` patterns.
pub fn check_approved_url(url: &str, patterns: &[Setting<String>]) -> Result<(), Error> {
    if !matches_approved_source(url, patterns) {
        return Err(Error::UnapprovedSourceError(url.to_owned()));
    }

    Ok(())
}

/// Fails unless one of the urls the repository can be fetched from matches
/// one of the `approvedSources` patterns; GitHub repositories can be fetched
/// from both their ssh and https urls, regardless of how they were written.
pub fn check_approved_git_source(source: &GitSource, patterns: &[Setting<String>]) -> Result<(), Error> {
    let urls
        = source.to_urls();

    if urls.iter().any(|url| matches_approved_source(url, patterns)) {
        return Ok(());
    }

    // The https url of GitHub repositories comes last, and is the one we
    // suggest approving in the error message
    Err(Error::UnapprovedSourceError(urls.last().cloned().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(values: &[&str]) -> Vec<Setting<String>> {
        values.iter()
            .map(|value| Setting::new(value.to_string(), Default::default()))
            .collect()
    }

    fn github(owner: &str, repository: &str) -> GitSource {
        GitSource::GitHub {owner: owner.to_string(), repository: repository.to_string()}
    }

    #[test]
    fn rejects_every_source_when_no_pattern_is_approved() {
        assert!(!matches_approved_source("https://github.com/yarnpkg/util-deprecate.git", &[]));
        assert!(!matches_approved_source("https://example.com/tarballs/pkg-1.0.0.tgz", &[]));
    }

    #[test]
    fn matches_approved_repository_patterns() {
        let patterns = patterns(&["https://github.com/yarnpkg/*"]);

        assert!(matches_approved_source("https://github.com/yarnpkg/util-deprecate.git", &patterns));
        assert!(!matches_approved_source("https://github.com/other/repo.git", &patterns));
        assert!(!matches_approved_source("git@github.com:yarnpkg/util-deprecate.git", &patterns));
    }

    #[test]
    fn matches_tarball_urls_against_the_full_url() {
        let patterns = patterns(&["https://example.com/tarballs/*"]);

        assert!(matches_approved_source("https://example.com/tarballs/pkg-1.0.0.tgz", &patterns));
        assert!(matches_approved_source("https://example.com/tarballs/pkg-1.0.0.tgz?token=abc", &patterns));
        assert!(!matches_approved_source("https://example.com/tarballs/nested/pkg-1.0.0.tgz", &patterns));
        assert!(!matches_approved_source("https://example.com/other/pkg-1.0.0.tgz", &patterns));
        assert!(!matches_approved_source("https://evil.example/https://example.com/tarballs/pkg-1.0.0.tgz", &patterns));
    }

    #[test]
    fn matches_everything_with_a_double_star() {
        let patterns = patterns(&["**"]);

        assert!(matches_approved_source("https://example.com/tarballs/nested/pkg-1.0.0.tgz", &patterns));
        assert!(matches_approved_source("git@github.com:yarnpkg/util-deprecate.git", &patterns));
    }

    #[test]
    fn approves_github_repositories_through_either_of_their_urls() {
        assert!(check_approved_git_source(&github("yarnpkg", "util-deprecate"), &patterns(&["https://github.com/yarnpkg/*"])).is_ok());
        assert!(check_approved_git_source(&github("yarnpkg", "util-deprecate"), &patterns(&["git@github.com:yarnpkg/*"])).is_ok());
        assert!(check_approved_git_source(&github("yarnpkg", "util-deprecate"), &patterns(&["https://github.com/other/*"])).is_err());
    }

    #[test]
    fn matches_other_repositories_against_their_url_only() {
        let source
            = GitSource::Url("git@gitlab.com:yarnpkg/repo.git".to_string());

        assert!(check_approved_git_source(&source, &patterns(&["git@gitlab.com:yarnpkg/*"])).is_ok());
        assert!(check_approved_git_source(&source, &patterns(&["https://gitlab.com/yarnpkg/*"])).is_err());
    }

    #[test]
    fn reports_the_https_url_of_github_repositories() {
        let Err(Error::UnapprovedSourceError(url)) = check_approved_git_source(&github("yarnpkg", "util-deprecate"), &[]) else {
            panic!("The repository shouldn't be approved");
        };

        assert_eq!(url, "https://github.com/yarnpkg/util-deprecate.git");
    }

    #[test]
    fn reports_the_source_and_how_to_approve_it() {
        let message
            = Error::UnapprovedSourceError("https://github.com/yarnpkg/util-deprecate.git".to_string()).to_string();

        assert_eq!(message, "Request to 'https://github.com/yarnpkg/util-deprecate.git' has been blocked because it doesn't match any of the patterns in 'approvedSources'. To approve it, add a matching pattern (for example 'https://github.com/yarnpkg/util-deprecate.git') to 'approvedSources' in your .yarnrc.yml, or use '**' to approve all git repositories and tarball URLs.");
    }
}
