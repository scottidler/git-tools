use clap::{Parser, ValueEnum};
use common::language::matches_language;
use eyre::{Result, eyre};
use log::{LevelFilter, debug};
use reqwest::{Client, header};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::{env, fmt, fs};

// Built-in version from build.rs via env!("BUILD_VERSION")

#[derive(Parser, Debug)]
#[clap(author, version, about, long_about = None)]
#[command(name = "ls-github-repos", about = "list all repos under an org or user")]
#[command(version = env!("BUILD_VERSION"))]
#[command(author = "Scott A. Idler <scott.a.idler@gmail.com>")]
#[command(arg_required_else_help = true)]
struct Cli {
    // `-l` is taken by `--lang`, so log-level is long-only here.
    #[arg(long, default_value_t = LevelFilter::Info, help = "log level: error, warn, info, debug, trace")]
    log_level: LevelFilter,

    #[clap(value_parser)]
    name: String,

    #[clap(short, long, default_value = "~/.config/github/tokens")]
    token_path: String,

    #[clap(short, long, value_enum, default_value = "org")]
    repo_type: RepoType,

    #[clap(short = 'A', long, action = clap::ArgAction::SetTrue)]
    archived: bool,

    #[clap(short = 'a', long, action = clap::ArgAction::SetTrue)]
    age: bool,

    #[clap(short, long, num_args = 1..)]
    lang: Vec<String>,

    #[clap(long, value_enum, num_args = 1.., ignore_case = true)]
    visibility: Vec<Visibility>,

    #[clap(long, action = clap::ArgAction::SetTrue)]
    show_visibility: bool,
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum, Debug)]
#[clap(rename_all = "kebab-case")]
enum Visibility {
    Public,
    Internal,
    Private,
}

impl fmt::Display for Visibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            match self {
                Visibility::Public => "public",
                Visibility::Internal => "internal",
                Visibility::Private => "private",
            }
        )
    }
}

/// Parse a repo's visibility from the GitHub API JSON.
/// Prefers the `visibility` field (public/internal/private); falls back to the
/// older boolean `private` field (public/private only, no internal) for API
/// responses that omit `visibility`.
fn parse_visibility(repo: &Value) -> Visibility {
    match repo["visibility"].as_str() {
        Some("public") => Visibility::Public,
        Some("internal") => Visibility::Internal,
        Some("private") => Visibility::Private,
        _ if repo["private"].as_bool().unwrap_or(false) => Visibility::Private,
        _ => Visibility::Public,
    }
}

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum, Debug)]
enum RepoType {
    User,
    Org,
}

impl RepoType {
    fn repo_url(&self, name: &str) -> String {
        match self {
            RepoType::User => format!("https://api.github.com/users/{}/repos", name),
            RepoType::Org => format!("https://api.github.com/orgs/{}/repos", name),
        }
    }
}

impl fmt::Display for RepoType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            match self {
                RepoType::User => "users",
                RepoType::Org => "orgs",
            }
        )
    }
}

const CONFIG_PATH: &str = "~/.config/ls-github-repos/ls-github-repos.yml";

#[derive(Deserialize)]
struct Config {
    tokens: HashMap<String, String>,
}

fn resolve_token(name: &str, token_path: &str) -> Result<String> {
    // Try YAML config first: maps name -> env var name
    let expanded_config = shellexpand::tilde(CONFIG_PATH).to_string();
    if let Ok(contents) = fs::read_to_string(&expanded_config) {
        let config: Config = serde_yaml::from_str(&contents).map_err(|e| eyre!("Failed to parse config: {}", e))?;
        if let Some(env_var) = config.tokens.get(name) {
            let token = env::var(env_var).map_err(|_| eyre!("env var '{}' (for '{}') is not set", env_var, name))?;
            let token = token.trim().to_string();
            if token.is_empty() {
                return Err(eyre!("env var '{}' (for '{}') is empty", env_var, name));
            }
            debug!("Resolved token for '{}' from env var '{}'", name, env_var);
            return Ok(token);
        }
    }

    // Fall back to file-based token: <token_path>/<name>.
    let expanded_token_path = shellexpand::tilde(token_path).to_string();
    let token_file_path = PathBuf::from(expanded_token_path).join(name);
    let token = match fs::read_to_string(&token_file_path) {
        Ok(t) => t,
        // A missing file is the common "no token configured for this name" case
        // (e.g. a typo'd org/user) - say so plainly and point at both mechanisms,
        // rather than surfacing a raw "Failed to read token file" IO error.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(eyre!(
                "no GitHub token configured for '{name}': add a '{name}: <ENV_VAR>' entry to {CONFIG_PATH}, \
                 or drop the token at '{}'",
                token_file_path.display()
            ));
        }
        Err(e) => {
            return Err(eyre!(
                "failed to read token file '{}': {}",
                token_file_path.display(),
                e
            ));
        }
    };
    let token = token.trim().to_string();
    debug!("Resolved token for '{}' from file", name);
    Ok(token)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Cli::parse();
    common::log::init(args.log_level, "ls-github-repos")?;

    let token = resolve_token(&args.name, &args.token_path)?;

    debug!("Trimmed token: '{}'", token);

    let repo_type = determine_repo_type(&args.name, &token).await?;
    let mut repo_data = ls_github_repos(repo_type, &args.name, args.archived, &token).await?;

    // Filter by language if --lang is specified
    if !args.lang.is_empty() {
        repo_data.retain(|repo| matches_language(repo.language.as_deref(), &args.lang));
    }

    // Filter by visibility if --visibility is specified
    if !args.visibility.is_empty() {
        repo_data.retain(|repo| args.visibility.contains(&repo.visibility));
    }

    // Sort based on the provided flag: if --age is set, sort by created_at (oldest first), otherwise sort alphabetically by repo name.
    if args.age {
        repo_data.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    } else {
        repo_data.sort_by(|a, b| a.name.cmp(&b.name));
    }

    for repo in repo_data {
        let mut columns = Vec::new();
        if args.age {
            columns.push(repo.created_at);
        }
        if args.show_visibility {
            columns.push(repo.visibility.to_string());
        }
        columns.push(repo.name);
        println!("{}", columns.join(" "));
    }
    Ok(())
}

async fn determine_repo_type(name: &str, token: &str) -> Result<RepoType> {
    let client = Client::new();
    let mut headers = header::HeaderMap::new();

    let auth_value = format!("token {}", token);
    headers.insert(
        "Authorization",
        header::HeaderValue::from_str(&auth_value)
            .map_err(|e| eyre!("Failed to parse 'Authorization' header value: {}", e))?,
    );
    headers.insert("User-Agent", header::HeaderValue::from_static("reqwest"));

    let user_url = format!("https://api.github.com/users/{}", name);

    let user_response = client.get(&user_url).headers(headers.clone()).send().await?;
    if user_response.status().is_success() {
        let user_data: Value = user_response.json().await?;
        if let Some(user_type) = user_data["type"].as_str() {
            debug!("GitHub API response for '{}': {:?}", name, user_data);
            match user_type {
                "User" => {
                    debug!("'{}' is identified as a User", name);
                    return Ok(RepoType::User);
                }
                "Organization" => {
                    debug!("'{}' is identified as an Organization", name);
                    return Ok(RepoType::Org);
                }
                _ => {
                    debug!("Unknown type for '{}': {}", name, user_type);
                }
            }
        }
    }

    Err(eyre!(
        "'{}' is neither a valid GitHub user nor organization, or your token lacks access.",
        name
    ))
}

struct Repo {
    name: String,
    created_at: String,
    language: Option<String>,
    visibility: Visibility,
}

async fn ls_github_repos(repo_type: RepoType, name: &str, archived: bool, token: &str) -> Result<Vec<Repo>> {
    let client = Client::new();
    let url = repo_type.repo_url(name);
    let mut headers = header::HeaderMap::new();
    let auth_value = format!("token {}", token);

    headers.insert(
        "Authorization",
        header::HeaderValue::from_str(&auth_value)
            .map_err(|e| eyre!("Failed to parse 'Authorization' header value: {}", e))?,
    );
    headers.insert("User-Agent", header::HeaderValue::from_static("reqwest"));
    headers.insert(
        "Accept",
        header::HeaderValue::from_static("application/vnd.github.v3+json"),
    );

    let mut repo_data = Vec::new();
    let mut page = 1;

    loop {
        let response = client
            .get(&url)
            .headers(headers.clone())
            .query(&[("page", page.to_string()), ("per_page", "100".to_string())])
            .send()
            .await?;

        let status = response.status();
        let response_text = response.text().await?;

        if !status.is_success() {
            return Err(eyre!("GitHub API error ({}): {}", status, response_text));
        }

        let response_json: Vec<Value> = serde_json::from_str(&response_text)
            .map_err(|e| eyre!("Error decoding response body: {}\nRaw response: {}", e, response_text))?;

        if response_json.is_empty() {
            break;
        }

        for repo in response_json {
            if (archived || !repo["archived"].as_bool().unwrap_or(false))
                && let (Some(repo_name), Some(created_at)) = (repo["full_name"].as_str(), repo["created_at"].as_str())
            {
                let date = created_at.get(..10).unwrap_or(created_at).to_string();
                let language = repo["language"].as_str().map(|s| s.to_owned());
                let visibility = parse_visibility(&repo);
                repo_data.push(Repo {
                    name: repo_name.to_owned(),
                    created_at: date,
                    language,
                    visibility,
                });
            }
        }
        page += 1;
    }

    Ok(repo_data)
}

#[cfg(test)]
mod tests;
