//! The base index in Kairos, for `kairos index update` (COLLIERY-T-1854,
//! COLLIERY-I-0264 "The flow").
//!
//! - **The connection.** The URL: `--url`, else `KAIROS_URL`, else the
//!   binding of the checkout ([`crate::project_config`]: a `[[project]]` of
//!   `config.toml`, then `[default]`), else the credential cache of `kairos
//!   login`. A worktree has the `[[project]]` of its clone: the entry
//!   matches the `origin` remote. The token: `KAIROS_KEY`, else
//!   `KAIROS_MCP_KEY` (an agent key or a service-account key, as the plugin
//!   and `scripts/render-references.sh` use), else the credential cache.
//!   [`crate::auth`] resolves both, as for each other command.
//! - **The repository.** `--repo`, else `repository` of the binding of the
//!   checkout, else the repository of Kairos whose
//!   `repo_url` is the `origin` remote of the checkout.
//! - **The branch point.** `git merge-base HEAD origin/<default branch>`
//!   (then the local default branch), else HEAD. Kairos gives the nearest
//!   indexed commit at or below it. The CLI also asks for the nearest index
//!   of `origin/<default branch>`, and takes the base with the smaller diff
//!   (KAIROS-T-0516): a clone that is only behind gets the index of the tip.
//! - **The changed files.** `git diff --name-only <base>` (the changes that
//!   are not committed too) and the files that git does not track and does
//!   not ignore.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kairos_client::{Error as ApiError, KairosClient};

use super::git_output;
use crate::auth::{self, Source};
use crate::credentials;
use crate::provider::CachedTokenProvider;

/// How long a short request to Kairos can take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// How long the download of an index can take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// The flags that choose the Kairos deployment and the repository.
#[derive(clap::Args, Debug, Default)]
pub struct RemoteArgs {
    /// The Kairos deployment. Default: KAIROS_URL, else the binding of the checkout (`kairos config show`), else the only deployment of `kairos login`
    #[arg(long)]
    pub url: Option<String>,
    /// The tenant, when the token is from `kairos login`. Default: `tenant` of the binding of the checkout (`kairos config show`), else the tenant of the login
    #[arg(long)]
    pub tenant: Option<String>,
    /// The repository in Kairos. Default: `repository` of the binding of the checkout (`kairos config show`), else the repository of the `origin` remote. The old name --repository still works
    #[arg(long = "repo", alias = "repository", value_name = "REPOSITORY")]
    pub repository: Option<String>,
}

/// The base index that Kairos has for the checkout.
pub struct Base {
    pub client: KairosClient,
    pub repository: String,
    /// The default branch of the repository.
    pub branch: String,
    /// The indexed commit.
    pub commit: String,
    /// The files of the checkout that differ from the commit.
    pub changed: usize,
    /// The summaries that the index uses.
    pub summaries: usize,
    /// The repository makes its summaries on Kairos, with a hosted
    /// provider (KAIROS-T-0343): the CLI links the pool and makes none.
    pub hosted: bool,
    /// The commit that the CLI asked for: the indexed commit is at or
    /// below it (KAIROS-T-0517).
    pub from: String,
    /// The commits from the indexed commit to `from`, as Kairos gave them.
    pub distance: usize,
    /// The commits from HEAD to `origin/<default>`, when HEAD is an
    /// ancestor of it and not the same commit (KAIROS-T-0517).
    pub behind: Option<usize>,
    /// KAIROS-T-0755: the index is the index of HEAD itself.
    pub exact: bool,
    /// When Kairos first wrote the index (RFC 3339), and when it last did:
    /// a rebuilt index of the same commit has a new `updated_at`.
    pub created_at: String,
    pub updated_at: String,
}

impl Base {
    pub fn short(&self) -> &str {
        short(&self.commit)
    }

    /// Download the index file of the base commit. A failed download is
    /// tried again after [`RETRY_WAITS`] (KAIROS-T-0755); the error names
    /// the tries and the last failure.
    pub async fn download(&self) -> Result<Vec<u8>, String> {
        retry(&RETRY_WAITS, || self.download_once()).await
    }

    async fn download_once(&self) -> Result<Vec<u8>, String> {
        download_file(
            &self.client,
            &self.repository,
            &self.commit,
            DOWNLOAD_TIMEOUT,
        )
        .await
    }

    /// `<commit>@<updated_at>`: the mark of this index as the checkout
    /// index records it (KAIROS-T-0755).
    pub fn mark(&self) -> String {
        format!("{}@{}", self.commit, self.updated_at)
    }
}

/// One download of the index file of `commit`, limited by `limit` for the
/// whole request, the body included (KAIROS-T-0806). The client's own
/// request timeout (60 s by default) is replaced, not added: an index of
/// 100 MB streams for longer than that.
async fn download_file(
    client: &KairosClient,
    repository: &str,
    commit: &str,
    limit: Duration,
) -> Result<Vec<u8>, String> {
    match client
        .clone()
        .with_timeout(limit)
        .download_code_index(repository, commit)
        .await
    {
        Ok(bytes) => Ok(bytes),
        Err(ApiError::Transport(e)) if e.is_timeout() => Err(format!(
            "the download did not end in {} s",
            limit.as_secs_f64()
        )),
        Err(e) => Err(e.to_string()),
    }
}

/// The waits before each try after a failed download (KAIROS-T-0755).
pub const RETRY_WAITS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(3),
    Duration::from_secs(9),
];

/// Run `attempt` until it works, with one more try after each wait of
/// `waits`. The error of the last try, with the count of the tries.
pub(super) async fn retry<T, F, Fut>(waits: &[Duration], mut attempt: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let mut tries = 0;
    loop {
        tries += 1;
        let why = match attempt().await {
            Ok(value) => return Ok(value),
            Err(why) => why,
        };
        match waits.get(tries - 1) {
            Some(wait) => tokio::time::sleep(*wait).await,
            None => {
                return Err(format!(
                    "the download failed {tries} times; the last failure: {why}"
                ));
            }
        }
    }
}

/// What Kairos gave for the checkout.
pub enum Found {
    /// Boxed: a `Base` holds a client and the texts of the index.
    Base(Box<Base>),
    /// No deployment is set: no URL and no `kairos login`.
    NotSet,
    /// The CLI could not connect to the deployment at the URL.
    Unreachable { url: String, why: String },
    /// Kairos answered, but it has no base index for the checkout. The text
    /// says why.
    NoBase(String),
}

pub fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}

/// Ask Kairos for the nearest base index of the checkout at `root`.
pub async fn find(root: &Path, args: &RemoteArgs) -> Found {
    let settings = match bound_settings(root) {
        Ok(settings) => settings,
        Err(why) => return Found::NoBase(why),
    };
    let (client, url) = match client(args, &settings) {
        Ok(Some(found)) => found,
        Ok(None) => return Found::NotSet,
        Err(why) => return Found::NoBase(why),
    };
    let unreachable = |why: String| Found::Unreachable {
        url: url.clone(),
        why,
    };

    let repositories = match within(client.list_repositories(None)).await {
        Ok(list) => list,
        Err(Failure::Unreachable(why)) => return unreachable(why),
        Err(Failure::Refused(why)) => {
            return Found::NoBase(format!("Kairos refused the request ({why})"));
        }
    };
    let repository = match pick_repository(root, args, &settings, &repositories) {
        Ok(repository) => repository,
        Err(why) => return Found::NoBase(why),
    };

    let point = branch_point(root, &repository.default_branch);
    let Some(point) = point else {
        return Found::NoBase("the checkout has no git commit".to_string());
    };
    let tip = git_output(
        root,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!(
                "refs/remotes/origin/{}^{{commit}}",
                repository.default_branch
            ),
        ],
    );
    let behind = tip.as_deref().and_then(|tip| behind_by(root, tip));
    let base_of = |nearest: Nearest, exact: bool| {
        Found::Base(Box::new(Base {
            repository: repository.slug.clone(),
            branch: repository.default_branch.clone(),
            commit: nearest.commit,
            changed: nearest.changed,
            summaries: nearest.summaries,
            from: nearest.from,
            distance: nearest.distance,
            behind,
            exact,
            created_at: nearest.created_at,
            updated_at: nearest.updated_at,
            // KAIROS-T-0358: the value that the server resolved (a
            // repository can follow the organization). A server from before
            // it sends no resolved value, so its own `hosted` counts too.
            hosted: [
                &repository.code_index_summaries_resolved,
                &repository.code_index_summaries,
            ]
            .contains(&&kairos_client::types_repositories::CodeIndexSummaries::Hosted),
            client: client.clone(),
        }))
    };
    // KAIROS-T-0755: the index of HEAD itself, when Kairos has it.
    let head = git_output(root, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]);
    let at_head = match &head {
        Some(head) => Some(nearest_of(&client, &repository.slug, root, head).await),
        None => None,
    };
    match at_head {
        Some(Asked::Unreachable(why)) => return unreachable(why),
        Some(Asked::Found(n)) if n.distance == 0 => return base_of(n, true),
        _ => {}
    }
    // KAIROS-T-0516: the nearest index of the branch point, and of the tip
    // of `origin/<default>`. A clone that is only behind has HEAD as its
    // branch point, and the nearest index below it can be old. The index of
    // the tip is a descendant, and the diff works in each direction.
    let first = match at_head {
        Some(asked) if head.as_deref() == Some(point.as_str()) => asked,
        _ => nearest_of(&client, &repository.slug, root, &point).await,
    };
    let second = match (&first, tip) {
        (Asked::Unreachable(_), _) => None,
        (Asked::Found(n), _) if n.changed == 0 => None,
        (_, Some(tip)) if tip != point => {
            Some(nearest_of(&client, &repository.slug, root, &tip).await)
        }
        _ => None,
    };
    let nearest = match (first, second) {
        (Asked::Found(a), Some(Asked::Found(b))) => choose(a, b),
        (Asked::Found(a), _) | (_, Some(Asked::Found(a))) => a,
        (Asked::Unreachable(why), _) => return unreachable(why),
        (Asked::NoBase(why), _) => return Found::NoBase(why),
    };
    base_of(nearest, false)
}

/// The repository of the checkout at `root` in `repositories`: `--repo`,
/// else `repository` of the binding of the checkout, else the repository
/// whose `repo_url` is the `origin` remote. The error says why none is.
fn pick_repository<'a>(
    root: &Path,
    args: &RemoteArgs,
    settings: &HashMap<String, String>,
    repositories: &'a [kairos_client::types_repositories::Repository],
) -> Result<&'a kairos_client::types_repositories::Repository, String> {
    let wanted = args
        .repository
        .clone()
        .or_else(|| settings.get("repository").cloned());
    let repository = match &wanted {
        Some(slug) => repositories
            .iter()
            .find(|r| &r.slug == slug || &r.id == slug),
        None => git_output(root, &["remote", "get-url", "origin"]).and_then(|origin| {
            let origin = normalized_remote(&origin);
            repositories
                .iter()
                .find(|r| normalized_remote(&r.repo_url) == origin)
        }),
    };
    repository.ok_or_else(|| match wanted {
        Some(slug) => format!("Kairos has no repository {slug:?}"),
        None => "no repository in Kairos has the `origin` remote of this checkout. \
                 Give `--repo`"
            .to_string(),
    })
}

/// The client and the slug of the repository of the checkout at `root`,
/// for `kairos index upload` (KAIROS-T-0592). The connection and the
/// repository come as for [`find`]. The error says what is missing.
pub async fn repository_of(
    root: &Path,
    args: &RemoteArgs,
) -> Result<(KairosClient, String), String> {
    let settings = bound_settings(root)?;
    let (client, url) = client(args, &settings)?.ok_or_else(|| {
        format!(
            "The CLI does not know the deployment. Use --url, set {}, or run `kairos login`",
            auth::URL_VAR
        )
    })?;
    let repositories = match within(client.list_repositories(None)).await {
        Ok(list) => list,
        Err(Failure::Unreachable(why)) => {
            return Err(format!("The CLI cannot reach Kairos at {url} ({why})"));
        }
        Err(Failure::Refused(why)) => return Err(format!("Kairos refused the request ({why})")),
    };
    let slug = pick_repository(root, args, &settings, &repositories)?
        .slug
        .clone();
    Ok((client, slug))
}

/// One nearest index that Kairos gave, and the files of the checkout that
/// differ from it.
#[derive(Debug, Clone, PartialEq)]
struct Nearest {
    commit: String,
    changed: usize,
    summaries: usize,
    from: String,
    distance: usize,
    created_at: String,
    updated_at: String,
}

/// The answer of Kairos to one request of the nearest index.
enum Asked {
    Found(Nearest),
    Unreachable(String),
    /// No base: the text says why.
    NoBase(String),
}

/// Ask Kairos for the nearest index at or below `from`, and count the files
/// of the checkout that differ from it.
async fn nearest_of(client: &KairosClient, slug: &str, root: &Path, from: &str) -> Asked {
    let nearest = match within(client.nearest_code_index(slug, from)).await {
        Ok(nearest) => nearest,
        Err(Failure::Unreachable(why)) => return Asked::Unreachable(why),
        Err(Failure::Refused(why)) => {
            return Asked::NoBase(format!(
                "Kairos has no index at or below commit {} ({why})",
                short(from)
            ));
        }
    };
    // KAIROS-T-0746: an index of another schema version is no base. A
    // server before 0.19.1 can give one; this CLI cannot read it.
    if let Some(found) = nearest
        .index
        .schema_version
        .filter(|found| *found != kairos_index::SCHEMA_VERSION)
    {
        // KAIROS-T-0768: a newer index means an old CLI, not an old server.
        let fix = if found > kairos_index::SCHEMA_VERSION {
            "Update the kairos CLI (`kairos self-update`), then restart the session with \
             `claude --resume`: the conversation stays"
        } else {
            "The Kairos server builds a new index of the repository after its upgrade"
        };
        return Asked::NoBase(format!(
            "the nearest index in Kairos, of commit {}, has schema version {found}, and this \
             CLI reads version {}. {fix}",
            short(&nearest.index.commit),
            kairos_index::SCHEMA_VERSION
        ));
    }
    let Some(changed) = changed_since(root, &nearest.index.commit) else {
        return Asked::NoBase(format!(
            "the checkout does not have commit {}",
            short(&nearest.index.commit)
        ));
    };
    Asked::Found(Nearest {
        commit: nearest.index.commit,
        changed,
        summaries: usize::try_from(nearest.index.summary_keys).unwrap_or(0),
        from: from.to_string(),
        distance: nearest.distance,
        created_at: nearest.index.created_at,
        updated_at: nearest.index.updated_at,
    })
}

/// The commits from HEAD to `tip`, when HEAD is an ancestor of `tip` and
/// not the same commit: the checkout is only behind (KAIROS-T-0517).
fn behind_by(root: &Path, tip: &str) -> Option<usize> {
    git_output(root, &["merge-base", "--is-ancestor", "HEAD", tip])?;
    let count = git_output(root, &["rev-list", "--count", &format!("HEAD..{tip}")])?;
    count.parse().ok().filter(|n| *n > 0)
}

/// The base with the smaller diff (KAIROS-T-0516): `of_point`, the index of
/// the branch point, on a tie.
fn choose(of_point: Nearest, of_tip: Nearest) -> Nearest {
    if of_tip.changed < of_point.changed {
        of_tip
    } else {
        of_point
    }
}

/// The client of the Kairos deployment of the checkout at `root`: the
/// connection of [`find`], with no flags (KAIROS-T-0360). `None` when no
/// deployment is set, the credentials do not resolve or `config.toml` does
/// not parse ([`find`] names that error). It sends no request.
pub fn connection(root: &Path) -> Option<KairosClient> {
    client(&RemoteArgs::default(), &bound_settings(root).ok()?)
        .ok()
        .flatten()
        .map(|(client, _)| client)
}

enum Failure {
    Unreachable(String),
    Refused(String),
}

/// A request with [`REQUEST_TIMEOUT`]. A transport error or a timeout is
/// `Unreachable`; an answer of the server that is an error is `Refused`.
async fn within<T>(
    request: impl std::future::Future<Output = Result<T, ApiError>>,
) -> Result<T, Failure> {
    match tokio::time::timeout(REQUEST_TIMEOUT, request).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(ApiError::Transport(e))) => Err(Failure::Unreachable(e.to_string())),
        Ok(Err(e)) => Err(Failure::Refused(e.to_string())),
        Err(_) => Err(Failure::Unreachable(format!(
            "no answer in {} s",
            REQUEST_TIMEOUT.as_secs()
        ))),
    }
}

/// The client and its URL, or `None` when no deployment is set.
fn client(
    args: &RemoteArgs,
    settings: &HashMap<String, String>,
) -> Result<Option<(KairosClient, String)>, String> {
    let env = auth::Env::from_process();
    let url = args
        .url
        .clone()
        .or_else(|| env.url.clone())
        .or_else(|| settings.get("deployment").cloned());
    let path = credentials::credentials_path().map_err(|e| e.to_string())?;
    let source = match auth::resolve(url.as_deref(), &env, || credentials::load(&path)) {
        Ok(source) => source,
        Err(_) if url.is_none() => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    // KAIROS-T-0595: the daily version check asks this deployment.
    match &source {
        Source::Key { deployment, .. } | Source::Cache { deployment, .. } => {
            auth::note_deployment(deployment)
        }
    }
    let (deployment, store) = match source {
        Source::Key {
            deployment,
            var,
            key,
        } => {
            let mut client = auth::key_client(&deployment, var, key);
            if let Some(tenant) = &args.tenant {
                client = client.with_tenant(tenant);
            }
            return Ok(Some((client, deployment)));
        }
        Source::Cache { deployment, store } => (deployment, store),
    };
    let entry = credentials::entry_for(&store, &deployment).map_err(|e| {
        format!(
            "{} Or set KAIROS_KEY to an agent key or a service-account key",
            e.to_string().replace('\n', " ")
        )
    })?;
    let provider = Arc::new(CachedTokenProvider::new(path, deployment.clone()));
    let mut client = KairosClient::new(&deployment, provider);
    if let Some(tenant) = login_tenant(args, settings, entry.tenant) {
        client = client.with_tenant(tenant);
    }
    Ok(Some((client, deployment)))
}

/// The tenant of a token from `kairos login` (KAIROS-T-0594): `--tenant`,
/// else `tenant` of the binding of the checkout, else the tenant of the
/// login. A key carries its tenant, so a key does not use the binding.
fn login_tenant(
    args: &RemoteArgs,
    settings: &HashMap<String, String>,
    cached: Option<String>,
) -> Option<String> {
    args.tenant
        .clone()
        .or_else(|| settings.get("tenant").cloned())
        .or(cached)
}

/// The settings of the checkout at `root` with the config of the person
/// (#270): its `[[project]]`, then `[default]`, by the keys of the binding.
/// A `config.toml` that does not parse is an error that names the file and
/// the line (KAIROS-T-0706).
fn bound_settings(root: &Path) -> Result<HashMap<String, String>, String> {
    crate::project_config::binding(root)
        .map(|b| b.as_settings())
        .map_err(|e| e.to_string())
}

/// A remote URL as `host/path`, in lower case, with no scheme, user,
/// `.git` or `/` at the end: `git@github.com:a/b.git` and
/// `https://github.com/a/b` give `github.com/a/b`.
pub(crate) fn normalized_remote(url: &str) -> String {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.to_string(),
        // scp form: user@host:path
        None => url.replacen(':', "/", 1),
    };
    let rest = rest.rsplit_once('@').map_or(rest.as_str(), |(_, r)| r);
    rest.trim_end_matches('/')
        .trim_end_matches(".git")
        .to_lowercase()
}

/// The commit that the checkout branched from: the merge base of HEAD and
/// the default branch, else HEAD.
fn branch_point(root: &Path, branch: &str) -> Option<String> {
    for reference in [
        format!("refs/remotes/origin/{branch}"),
        format!("refs/heads/{branch}"),
    ] {
        if let Some(base) = git_output(root, &["merge-base", "HEAD", &reference]) {
            return Some(base);
        }
    }
    git_output(root, &["rev-parse", "HEAD"])
}

/// The count of the files of the checkout that differ from `commit`: the
/// changed files, also those not committed, and the files that git does not
/// track and does not ignore. `None` if git cannot compare.
fn changed_since(root: &Path, commit: &str) -> Option<usize> {
    let diff = git_output(root, &["diff", "--name-only", "--no-renames", commit, "--"])?;
    let untracked = git_output(root, &["ls-files", "--others", "--exclude-standard"])?;
    let files: BTreeSet<&str> = diff
        .lines()
        .chain(untracked.lines())
        .filter(|l| !l.is_empty())
        .collect();
    Some(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A server that answers each request at once with the head, then sends
    /// the body of `parts` parts of 1 KB, one part after each `gap`.
    async fn slow_body_server(parts: usize, gap: Duration) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut request = [0u8; 4096];
                    let _ = socket.read(&mut request).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/vnd.sqlite3\r\n\
                         content-length: {}\r\nconnection: close\r\n\r\n",
                        parts * 1024
                    );
                    if socket.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    for _ in 0..parts {
                        tokio::time::sleep(gap).await;
                        if socket.write_all(&[7u8; 1024]).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://{addr}")
    }

    /// KAIROS-T-0806: a body that streams for longer than the client's
    /// request timeout, and less than the download limit, is downloaded in
    /// full.
    #[tokio::test]
    async fn the_download_limit_replaces_the_request_timeout() {
        let url = slow_body_server(6, Duration::from_millis(100)).await;
        let client = KairosClient::with_static_token(url, "test-token")
            .with_timeout(Duration::from_millis(200));
        let commit = "a".repeat(40);
        let bytes = download_file(&client, "repo", &commit, Duration::from_secs(10))
            .await
            .expect("the download ends");
        assert_eq!(bytes.len(), 6 * 1024);
    }

    /// KAIROS-T-0806: a download over its limit names the limit, not a
    /// failed connection.
    #[tokio::test]
    async fn a_download_over_its_limit_names_the_limit() {
        let url = slow_body_server(6, Duration::from_millis(100)).await;
        let client = KairosClient::with_static_token(url, "test-token");
        let commit = "a".repeat(40);
        let err = download_file(&client, "repo", &commit, Duration::from_millis(250))
            .await
            .expect_err("the download is cut");
        assert_eq!(err, "the download did not end in 0.25 s");
    }

    /// KAIROS-T-0755: a download that fails is tried once more after each
    /// wait; the error of the last try names the count of the tries.
    #[tokio::test]
    async fn a_download_is_tried_again_after_each_wait() {
        let waits = [Duration::ZERO, Duration::ZERO];
        let tries = std::cell::Cell::new(0);
        let got = retry(&waits, || {
            tries.set(tries.get() + 1);
            let n = tries.get();
            async move {
                if n < 3 {
                    Err(format!("try {n} failed"))
                } else {
                    Ok(n)
                }
            }
        })
        .await;
        assert_eq!(got, Ok(3));
        tries.set(0);
        let got: Result<(), String> = retry(&waits, || {
            tries.set(tries.get() + 1);
            let n = tries.get();
            async move { Err(format!("try {n} failed")) }
        })
        .await;
        assert_eq!(
            got,
            Err("the download failed 3 times; the last failure: try 3 failed".to_string())
        );
        assert_eq!(RETRY_WAITS.map(|w| w.as_secs()), [1, 3, 9]);
    }

    #[test]
    fn remotes_compare_with_no_scheme_user_or_suffix() {
        let https = normalized_remote("https://github.com/colliery-io/kairos");
        assert_eq!(https, "github.com/colliery-io/kairos");
        assert_eq!(
            normalized_remote("git@github.com:colliery-io/kairos.git"),
            https
        );
        assert_eq!(
            normalized_remote("ssh://git@GitHub.com/colliery-io/kairos/"),
            https
        );
        assert_ne!(
            normalized_remote("https://github.com/colliery-io/weir"),
            https
        );
    }

    /// KAIROS-T-0516: the base with the smaller diff, the branch point on a
    /// tie.
    #[test]
    fn the_base_with_the_smaller_diff_is_chosen() {
        let of = |commit: &str, changed| Nearest {
            commit: commit.into(),
            changed,
            summaries: 0,
            from: commit.into(),
            distance: 0,
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert_eq!(choose(of("a", 250), of("b", 1)).commit, "b");
        assert_eq!(choose(of("a", 3), of("b", 40)).commit, "a");
        assert_eq!(choose(of("a", 5), of("b", 5)).commit, "a");
    }

    /// KAIROS-T-0594: the tenant of a login is `--tenant`, else `tenant`
    /// of the binding, else the tenant of the login.
    #[test]
    fn the_tenant_of_a_login_reads_the_binding() {
        let settings: HashMap<String, String> =
            [("tenant".to_string(), "colliery".to_string())].into();
        let none = RemoteArgs::default();
        let flag = RemoteArgs {
            tenant: Some("flag".into()),
            ..RemoteArgs::default()
        };
        let cached = || Some("cached".to_string());
        assert_eq!(
            login_tenant(&flag, &settings, cached()).as_deref(),
            Some("flag")
        );
        assert_eq!(
            login_tenant(&none, &settings, cached()).as_deref(),
            Some("colliery")
        );
        assert_eq!(
            login_tenant(&none, &HashMap::new(), cached()).as_deref(),
            Some("cached")
        );
        assert_eq!(login_tenant(&none, &HashMap::new(), None), None);
    }
}
