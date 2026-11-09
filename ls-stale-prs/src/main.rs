use chrono::{DateTime, Utc};
use clap::Parser;
use common::parallel::ParallelExecutor;
use common::repo::RepoDiscovery;
use eyre::{Context, Result};
use log::{LevelFilter, debug};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Write};
use std::process::Command;

#[derive(Parser, Debug)]
#[command(name = "stale-prs", about = "Generate a YAML report of stale PRs.")]
#[command(author = "Scott A. Idler <scott.a.idler@gmail.com>")]
#[command(version = env!("BUILD_VERSION"))]
struct Cli {
    #[arg(short = 'l', long, default_value_t = LevelFilter::Info, help = "log level: error, warn, info, debug, trace")]
    log_level: LevelFilter,

    #[arg(help = "Number of days to consider a PR stale.")]
    days: i64,

    /// Show detailed output (full YAML-style listing)
    #[arg(short = 'd', long = "detailed")]
    detailed: bool,

    /// One or more paths to Git repos (defaults to current directory)
    #[arg(value_name = "PATH", default_values = &["."], num_args = 0..)]
    paths: Vec<String>,
}

#[derive(Serialize, Debug)]
struct AuthorPRs {
    prs: Vec<HashMap<String, i64>>,
    count: usize,
}

#[derive(Deserialize, Debug)]
struct GhPr {
    title: String,
    number: u64,
    #[serde(rename = "createdAt")]
    created_at: String,
    author: Option<Author>,
}

#[derive(Deserialize, Debug)]
struct Author {
    login: String,
}

fn main() -> Result<()> {
    let args = Cli::parse();
    common::log::init(args.log_level, "ls-stale-prs")?;

    // Discover repositories from the provided paths
    let discovery = RepoDiscovery::new(args.paths);
    let repos = discovery.discover().context("failed to scan for repositories")?;

    // Process each repository in parallel
    let executor = ParallelExecutor::new(repos);
    #[allow(clippy::type_complexity)]
    let repo_detailed_data: Vec<(String, Vec<(String, i64, String)>)> = executor.execute(|repo_info| {
        debug!("Processing repo: {} ({})", repo_info.slug, repo_info.path.display());

        // Query stale PRs for this repository
        match get_stale_prs(args.days, &repo_info.slug) {
            Ok(pr_list) => {
                if !pr_list.is_empty() {
                    Ok(Some((repo_info.slug.clone(), pr_list)))
                } else {
                    Ok(None)
                }
            }
            Err(e) => Err(e),
        }
    });

    if args.detailed {
        generate_full_yaml(&repo_detailed_data)?;
    } else {
        print_hierarchical_summary(&repo_detailed_data);
    }

    Ok(())
}

/// Queries the GitHub CLI for pull requests, filtering those older than the specified days.
fn get_stale_prs(days: i64, reposlug: &str) -> Result<Vec<(String, i64, String)>> {
    // Use the GitHub CLI to list PRs in JSON format.
    let output = Command::new("gh")
        .args([
            "pr",
            "list",
            "--repo",
            reposlug,
            "--limit",
            "100",
            "--json",
            "title,number,createdAt,author",
        ])
        .output()
        .wrap_err("Failed to execute gh command")?;
    if !output.status.success() {
        return Err(eyre::eyre!("gh command failed to execute properly"));
    }
    let stdout = String::from_utf8(output.stdout)?;
    debug!("gh output: {}", stdout);

    let pr_entries: Vec<GhPr> = serde_json::from_str(&stdout).wrap_err("Failed to parse gh JSON output")?;

    let now: DateTime<Utc> = Utc::now();
    // Filter PRs based on their age.
    let stale_prs: Vec<(String, i64, String)> = pr_entries
        .into_iter()
        .filter_map(|pr| {
            let created_at = DateTime::parse_from_rfc3339(&pr.created_at).ok()?.with_timezone(&Utc);
            let age_days = (now - created_at).num_days();
            if age_days >= days {
                // Use the author login, defaulting to "Unknown" if not available.
                let author = pr.author.map(|a| a.login).unwrap_or_else(|| "Unknown".to_string());
                let title_with_number = format!("{} (pr {})", pr.title, pr.number);
                Some((title_with_number, age_days, author))
            } else {
                None
            }
        })
        .collect();

    Ok(stale_prs)
}

/// Print hierarchical summary: repo -> user (count, max)
#[allow(clippy::type_complexity)]
fn print_hierarchical_summary(repo_data: &[(String, Vec<(String, i64, String)>)]) {
    for (repo_slug, pr_list) in repo_data {
        println!("{}:", repo_slug);

        // Group PRs by author and calculate count/max for each
        let mut author_stats: HashMap<String, (usize, i64)> = HashMap::new();

        for (_, days, author) in pr_list {
            let entry = author_stats.entry(author.clone()).or_insert((0, 0));
            entry.0 += 1; // count
            entry.1 = entry.1.max(*days); // max age
        }

        // Sort authors by max age (descending) for consistent output
        let mut sorted_authors: Vec<_> = author_stats.iter().collect();
        sorted_authors.sort_by_key(|a| std::cmp::Reverse(a.1.1));

        for (author, (count, max_age)) in sorted_authors {
            println!("  {}: ({}, {})", author, count, max_age);
        }
        println!(); // Empty line between repos
    }
}

/// Generate full YAML with individual PRs (detailed output)
#[allow(clippy::type_complexity)]
fn generate_full_yaml(repo_data: &[(String, Vec<(String, i64, String)>)]) -> Result<()> {
    let mut repo_dict: HashMap<String, HashMap<String, AuthorPRs>> = HashMap::new();

    for (repo_slug, pr_list) in repo_data {
        // Group PRs by author first
        let mut author_prs: HashMap<String, Vec<(String, i64)>> = HashMap::new();

        for (pr_title, days, author) in pr_list {
            author_prs
                .entry(author.clone())
                .or_default()
                .push((pr_title.clone(), *days));
        }

        // Now create the authors_dict with sorted PRs
        let mut authors_dict: HashMap<String, AuthorPRs> = HashMap::new();

        for (author, mut prs) in author_prs {
            // Sort PRs by days (descending - oldest first)
            prs.sort_by_key(|a| std::cmp::Reverse(a.1));

            let pr_maps: Vec<HashMap<String, i64>> = prs
                .into_iter()
                .map(|(pr_title, days)| HashMap::from([(pr_title, days)]))
                .collect();

            let count = pr_maps.len();
            authors_dict.insert(author, AuthorPRs { prs: pr_maps, count });
        }

        repo_dict.insert(repo_slug.clone(), authors_dict);
    }

    let yaml_data = serde_yaml::to_string(&repo_dict).wrap_err("Failed to serialize data to YAML")?;
    io::stdout()
        .write_all(yaml_data.as_bytes())
        .wrap_err("Failed to write YAML to stdout")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;
    use tempfile::TempDir;

    fn create_test_repo_with_remote(temp_dir: &TempDir, repo_name: &str, remote_url: &str) -> std::path::PathBuf {
        let repo_path = temp_dir.path().join(repo_name);
        fs::create_dir_all(&repo_path).unwrap();

        // Initialize git repo
        Command::new("git")
            .current_dir(&repo_path)
            .args(["init"])
            .output()
            .unwrap();

        // Add a remote origin
        Command::new("git")
            .current_dir(&repo_path)
            .args(["remote", "add", "origin", remote_url])
            .output()
            .unwrap();

        repo_path
    }

    #[test]
    fn test_repo_discovery_integration() {
        let temp_dir = TempDir::new().unwrap();
        let _repo1 = create_test_repo_with_remote(&temp_dir, "repo1", "git@github.com:org1/repo1.git");
        let _repo2 = create_test_repo_with_remote(&temp_dir, "repo2", "https://github.com/org2/repo2.git");

        let discovery = RepoDiscovery::new(vec![temp_dir.path().to_string_lossy().to_string()]);
        let repos = discovery.discover().unwrap();

        assert_eq!(repos.len(), 2);
        assert!(
            repos
                .iter()
                .any(|r| r.path.file_name().unwrap() == "repo1" && r.slug == "org1/repo1")
        );
        assert!(
            repos
                .iter()
                .any(|r| r.path.file_name().unwrap() == "repo2" && r.slug == "org2/repo2")
        );
    }

    #[test]
    fn test_cli_parsing_with_paths() {
        use clap::Parser;

        // Test default path
        let cli = Cli::parse_from(["ls-stale-prs", "30"]);
        assert_eq!(cli.days, 30);
        assert_eq!(cli.paths, vec!["."]);

        // Test custom paths
        let cli = Cli::parse_from(["ls-stale-prs", "15", "/path1", "/path2"]);
        assert_eq!(cli.days, 15);
        assert_eq!(cli.paths, vec!["/path1", "/path2"]);
    }

    #[test]
    fn test_cli_parsing_with_detailed_flag() {
        use clap::Parser;

        // Test detailed flag
        let cli = Cli::parse_from(["ls-stale-prs", "30", "--detailed"]);
        assert_eq!(cli.days, 30);
        assert!(cli.detailed);
        assert_eq!(cli.paths, vec!["."]);

        // Test short form
        let cli = Cli::parse_from(["ls-stale-prs", "15", "-d", "/path1"]);
        assert_eq!(cli.days, 15);
        assert!(cli.detailed);
        assert_eq!(cli.paths, vec!["/path1"]);

        // Test default (no detailed flag)
        let cli = Cli::parse_from(["ls-stale-prs", "45"]);
        assert!(!cli.detailed);
    }

    #[test]
    fn test_author_prs_structure() {
        let author_prs = AuthorPRs {
            prs: vec![
                [("Test PR".to_string(), 5)].iter().cloned().collect(),
                [("Another PR".to_string(), 10)].iter().cloned().collect(),
            ],
            count: 2,
        };

        assert_eq!(author_prs.count, 2);
        assert_eq!(author_prs.prs.len(), 2);
    }

    #[test]
    #[allow(clippy::type_complexity)]
    fn test_print_hierarchical_summary_empty() {
        let repo_data: Vec<(String, Vec<(String, i64, String)>)> = vec![];

        // Test that function handles empty input without panicking
        print_hierarchical_summary(&repo_data);
        // If we get here, the function didn't panic - that's good
    }

    #[test]
    fn test_print_hierarchical_summary_with_data() {
        let repo_data = vec![
            (
                "org1/repo1".to_string(),
                vec![
                    ("PR 1 (pr 100)".to_string(), 45, "user1".to_string()),
                    ("PR 2 (pr 200)".to_string(), 30, "user1".to_string()),
                    ("PR 3 (pr 300)".to_string(), 120, "user2".to_string()),
                ],
            ),
            (
                "org2/repo2".to_string(),
                vec![("PR 4 (pr 400)".to_string(), 89, "user3".to_string())],
            ),
        ];

        // Test that function handles data without panicking
        print_hierarchical_summary(&repo_data);
        // If we get here, the function didn't panic with real data

        // Verify the data structure is correct
        assert_eq!(repo_data.len(), 2);
        assert_eq!(repo_data[0].0, "org1/repo1");
        assert_eq!(repo_data[0].1.len(), 3);
        assert_eq!(repo_data[1].0, "org2/repo2");
        assert_eq!(repo_data[1].1.len(), 1);
    }

    #[test]
    fn test_generate_full_yaml_with_data() {
        let repo_data = vec![(
            "test/repo1".to_string(),
            vec![
                ("Fix bug (pr 123)".to_string(), 10, "user1".to_string()),
                ("Add feature (pr 456)".to_string(), 15, "user2".to_string()),
            ],
        )];

        // Test that function handles data without panicking
        let result = generate_full_yaml(&repo_data);
        assert!(result.is_ok());
    }

    #[test]
    fn test_max_age_calculation() {
        // Test data that mimics get_stale_prs output: (title, age, author)
        let pr_list = [
            ("PR 1 (pr 100)".to_string(), 10, "user1".to_string()),
            ("PR 2 (pr 200)".to_string(), 25, "user2".to_string()),
            ("PR 3 (pr 300)".to_string(), 15, "user1".to_string()),
        ];

        // Test max age calculation
        let max_age = pr_list.iter().map(|(_, age, _)| *age).max().unwrap_or(0);
        assert_eq!(max_age, 25);

        // Test count
        assert_eq!(pr_list.len(), 3);
    }

    #[test]
    fn test_parallel_executor_integration() {
        // Test that ParallelExecutor works with RepoInfo
        use common::repo::RepoInfo;
        use std::path::PathBuf;

        let repos = vec![
            RepoInfo::new(PathBuf::from("/test1"), "owner/repo1".to_string()),
            RepoInfo::new(PathBuf::from("/test2"), "owner/repo2".to_string()),
        ];

        let executor = ParallelExecutor::new(repos);
        let results: Vec<String> = executor.execute(|repo_info| {
            // Simple test function that returns the repo slug
            Ok(Some(repo_info.slug.clone()))
        });

        assert_eq!(results.len(), 2);
        assert!(results.contains(&"owner/repo1".to_string()));
        assert!(results.contains(&"owner/repo2".to_string()));
    }

    #[test]
    fn test_get_stale_prs_blocking() {
        // Test that get_stale_prs works as a blocking function
        // This will fail if gh is not installed, but that's expected in CI
        let result = get_stale_prs(30, "nonexistent/repo");

        // We expect this to fail (repo doesn't exist), but it should be a proper Result
        assert!(result.is_err());
    }

    #[test]
    fn test_pr_sorting_by_days() {
        use std::collections::HashMap;

        // Test data with multiple PRs per author, unsorted
        let repo_data = vec![(
            "test/repo1".to_string(),
            vec![
                ("Old PR (pr 100)".to_string(), 30, "user1".to_string()),
                ("Newer PR (pr 200)".to_string(), 10, "user1".to_string()),
                ("Oldest PR (pr 300)".to_string(), 50, "user1".to_string()),
                ("Middle PR (pr 400)".to_string(), 20, "user1".to_string()),
                ("Single PR (pr 500)".to_string(), 15, "user2".to_string()),
            ],
        )];

        // Manually run the sorting logic to test it
        let mut repo_dict: HashMap<String, HashMap<String, AuthorPRs>> = HashMap::new();

        for (repo_slug, pr_list) in &repo_data {
            // Group PRs by author first
            let mut author_prs: HashMap<String, Vec<(String, i64)>> = HashMap::new();

            for (pr_title, days, author) in pr_list {
                author_prs
                    .entry(author.clone())
                    .or_default()
                    .push((pr_title.clone(), *days));
            }

            // Now create the authors_dict with sorted PRs
            let mut authors_dict: HashMap<String, AuthorPRs> = HashMap::new();

            for (author, mut prs) in author_prs {
                // Sort PRs by days (descending - oldest first)
                prs.sort_by_key(|a| std::cmp::Reverse(a.1));

                let pr_maps: Vec<HashMap<String, i64>> = prs
                    .into_iter()
                    .map(|(pr_title, days)| HashMap::from([(pr_title, days)]))
                    .collect();

                let count = pr_maps.len();
                authors_dict.insert(author, AuthorPRs { prs: pr_maps, count });
            }

            repo_dict.insert(repo_slug.clone(), authors_dict);
        }

        // Verify user1's PRs are sorted correctly (descending by days)
        let user1_prs = &repo_dict["test/repo1"]["user1"].prs;
        assert_eq!(user1_prs.len(), 4);

        // Extract the days values to verify sorting
        let days: Vec<i64> = user1_prs
            .iter()
            .map(|pr_map| *pr_map.values().next().unwrap())
            .collect();

        // Should be sorted: [50, 30, 20, 10] (oldest first)
        assert_eq!(days, vec![50, 30, 20, 10]);

        // Verify the PR titles are in the correct order
        let pr_titles: Vec<String> = user1_prs
            .iter()
            .map(|pr_map| pr_map.keys().next().unwrap().clone())
            .collect();

        assert_eq!(
            pr_titles,
            vec![
                "Oldest PR (pr 300)".to_string(),
                "Old PR (pr 100)".to_string(),
                "Middle PR (pr 400)".to_string(),
                "Newer PR (pr 200)".to_string()
            ]
        );

        // Verify user2 has single PR
        let user2_prs = &repo_dict["test/repo1"]["user2"].prs;
        assert_eq!(user2_prs.len(), 1);
        assert_eq!(*user2_prs[0].values().next().unwrap(), 15);
    }
}
