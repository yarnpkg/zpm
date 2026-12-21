//! Publishing the report as an artifact of the pull request it describes,
//! from the GitHub Actions job that runs on it.

use serde_json::{json, Value};

use crate::{error::Error, http::HttpClient};

const DEFAULT_API_URL: &str = "https://api.github.com";
const DEFAULT_SERVER_URL: &str = "https://github.com";

/// The version of the REST API the artifact endpoints are documented for.
const API_VERSION: &str = "2026-03-10";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,

    /// The commit the pull request wants to merge; the artifact is attached
    /// to it, so that GitHub can tell when it gets outdated
    pub head_sha: Option<String>,

    /// The tip of the branch the pull request targets
    pub base_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubContext {
    pub api_url: String,
    pub server_url: String,

    /// The repository the workflow runs for, as `owner/name`
    pub repository: String,

    pub pull_request: Option<PullRequest>,
    pub token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedArtifact {
    pub url: String,

    /// Whether the artifact is a new one rather than a new version of the
    /// one a previous run published
    pub created: bool,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

/// Finds the pull request a workflow runs for, from the payload of the
/// event that triggered it.
///
/// The `pull_request` events describe it entirely. The comments made on a
/// pull request only come with its number, and so does the ref of the
/// workflows that run on its merge commit.
pub fn find_pull_request(event: &Value, git_ref: Option<&str>) -> Option<PullRequest> {
    let sha_of
        = |value: Option<&Value>| value.and_then(|value| value.get("sha")).and_then(Value::as_str).map(|sha| sha.to_string());

    if let Some(pull_request) = event.get("pull_request") {
        if let Some(number) = pull_request.get("number").and_then(Value::as_u64) {
            return Some(PullRequest {
                number,
                head_sha: sha_of(pull_request.get("head")),
                base_sha: sha_of(pull_request.get("base")),
            });
        }
    }

    if let Some(issue) = event.get("issue") {
        if issue.get("pull_request").is_some() {
            if let Some(number) = issue.get("number").and_then(Value::as_u64) {
                return Some(PullRequest {number, head_sha: None, base_sha: None});
            }
        }
    }

    let number
        = git_ref?
            .strip_prefix("refs/pull/")?
            .split('/')
            .next()?
            .parse()
            .ok()?;

    Some(PullRequest {number, head_sha: None, base_sha: None})
}

impl GithubContext {
    /// Describes the workflow run the command is part of; none outside of
    /// GitHub Actions.
    pub fn detect(env: impl Fn(&str) -> Option<String>) -> Option<GithubContext> {
        if env("GITHUB_ACTIONS").as_deref() != Some("true") {
            return None;
        }

        let repository
            = non_empty(env("GITHUB_REPOSITORY"))?;

        let event
            = non_empty(env("GITHUB_EVENT_PATH"))
                .and_then(|path| std::fs::read(path).ok())
                .and_then(|content| serde_json::from_slice::<Value>(&content).ok())
                .unwrap_or(Value::Null);

        let trim_url
            = |url: String| url.trim_end_matches('/').to_string();

        Some(GithubContext {
            api_url: non_empty(env("GITHUB_API_URL")).map(trim_url).unwrap_or_else(|| DEFAULT_API_URL.to_string()),
            server_url: non_empty(env("GITHUB_SERVER_URL")).map(trim_url).unwrap_or_else(|| DEFAULT_SERVER_URL.to_string()),
            repository,
            pull_request: find_pull_request(&event, env("GITHUB_REF").as_deref()),
            // Workflows don't expose their token unless asked to; both
            // names are the ones the GitHub tools read it from
            token: non_empty(env("GITHUB_TOKEN")).or_else(|| non_empty(env("GH_TOKEN"))),
        })
    }

    pub fn from_env() -> Option<GithubContext> {
        Self::detect(|name| std::env::var(name).ok())
    }

    pub fn repository_url(&self) -> String {
        format!("{}/{}", self.server_url, self.repository)
    }
}

fn artifact_url(context: &GithubContext, pull_request: &PullRequest, name: &str) -> Result<url::Url, Error> {
    let base
        = format!("{}/repos/{}/pulls/{}/artifacts", context.api_url, context.repository, pull_request.number);

    let mut url
        = url::Url::parse(&base)
            .map_err(|_| Error::InvalidUrl(base.clone()))?;

    // The name is free-form (it can contain spaces); pushing it as a path
    // segment takes care of escaping it
    url.path_segments_mut()
        .map_err(|_| Error::InvalidUrl(base.clone()))?
        .push(name);

    Ok(url)
}

/// Publishes an HTML document as an artifact of a pull request. Publishing
/// under a name that already exists replaces the previous document, so each
/// push updates the same artifact rather than piling up new ones.
pub async fn publish_artifact(http_client: &HttpClient, context: &GithubContext, pull_request: &PullRequest, name: &str, html: &str) -> Result<PublishedArtifact, Error> {
    let token
        = context.token.as_deref()
            .ok_or(Error::GithubTokenNotFound)?;

    let mut payload = json!({
        "type": "embedded_html",
        "body": html,
    });

    if let Some(head_sha) = &pull_request.head_sha {
        payload["commit_oid"] = json!(head_sha);
    }

    let response
        = http_client.put(artifact_url(context, pull_request, name)?)?
            .enable_status_check(false)
            .header("authorization", Some(format!("Bearer {}", token)))
            .header("accept", Some("application/vnd.github+json"))
            .header("content-type", Some("application/json"))
            .header("user-agent", Some("yarn"))
            .header("x-github-api-version", Some(API_VERSION))
            .body(payload.to_string())
            .send()
            .await?;

    let status
        = response.status();

    let body: Value
        = serde_json::from_str(&response.text().await?)
            .unwrap_or(Value::Null);

    if !status.is_success() {
        let message
            = body.get("message").and_then(Value::as_str)
                .unwrap_or("no details were given")
                .to_string();

        return Err(Error::GithubArtifactError {status: status.as_u16(), message});
    }

    // The API doesn't return the address of the page that shows the
    // artifact; it's derived from the number it gave to the artifact
    let url = match body.get("number").and_then(Value::as_u64) {
        Some(number) => format!("{}/pull/{}/artifacts/{}", context.repository_url(), pull_request.number, number),
        None => format!("{}/pull/{}", context.repository_url(), pull_request.number),
    };

    Ok(PublishedArtifact {
        url,
        created: status.as_u16() == 201,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn context() -> GithubContext {
        GithubContext {
            api_url: DEFAULT_API_URL.to_string(),
            server_url: DEFAULT_SERVER_URL.to_string(),
            repository: "yarnpkg/zpm".to_string(),
            pull_request: None,
            token: None,
        }
    }

    #[test]
    fn finds_the_pull_request_of_pull_request_events() {
        let event = json!({
            "pull_request": {
                "number": 42,
                "head": {"sha": "1111111111111111111111111111111111111111"},
                "base": {"sha": "2222222222222222222222222222222222222222"},
            },
        });

        assert_eq!(find_pull_request(&event, Some("refs/pull/42/merge")), Some(PullRequest {
            number: 42,
            head_sha: Some("1111111111111111111111111111111111111111".to_string()),
            base_sha: Some("2222222222222222222222222222222222222222".to_string()),
        }));
    }

    #[test]
    fn finds_the_pull_request_a_comment_was_made_on() {
        let on_pull_request
            = json!({"issue": {"number": 7, "pull_request": {"url": "https://example.org"}}});
        let on_issue
            = json!({"issue": {"number": 7}});

        assert_eq!(find_pull_request(&on_pull_request, None).map(|pull_request| pull_request.number), Some(7));
        assert_eq!(find_pull_request(&on_issue, None), None);
    }

    #[test]
    fn falls_back_to_the_ref_of_the_workflow() {
        assert_eq!(find_pull_request(&Value::Null, Some("refs/pull/123/merge")).map(|pull_request| pull_request.number), Some(123));
        assert_eq!(find_pull_request(&Value::Null, Some("refs/heads/main")), None);
        assert_eq!(find_pull_request(&Value::Null, None), None);
    }

    #[test]
    fn only_detects_github_actions() {
        let detect = |entries: &[(&str, &str)]| {
            let env = entries.iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect::<BTreeMap<_, _>>();

            GithubContext::detect(|name| env.get(name).cloned())
        };

        assert_eq!(detect(&[("GITHUB_REPOSITORY", "yarnpkg/zpm")]), None);
        assert_eq!(detect(&[("GITHUB_ACTIONS", "true")]), None);

        let context = detect(&[
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_REPOSITORY", "yarnpkg/zpm"),
            ("GITHUB_REF", "refs/pull/12/merge"),
            ("GITHUB_API_URL", "https://github.example.org/api/v3/"),
            ("GITHUB_TOKEN", "secret"),
        ]).unwrap();

        assert_eq!(context.api_url, "https://github.example.org/api/v3");
        assert_eq!(context.server_url, DEFAULT_SERVER_URL);
        assert_eq!(context.pull_request.map(|pull_request| pull_request.number), Some(12));
        assert_eq!(context.token.as_deref(), Some("secret"));
    }

    #[test]
    fn escapes_the_name_of_the_artifact() {
        let pull_request
            = PullRequest {number: 3, head_sha: None, base_sha: None};

        assert_eq!(
            artifact_url(&context(), &pull_request, "yarn-report").unwrap().as_str(),
            "https://api.github.com/repos/yarnpkg/zpm/pulls/3/artifacts/yarn-report",
        );

        assert_eq!(
            artifact_url(&context(), &pull_request, "Yarn report").unwrap().as_str(),
            "https://api.github.com/repos/yarnpkg/zpm/pulls/3/artifacts/Yarn%20report",
        );
    }
}
