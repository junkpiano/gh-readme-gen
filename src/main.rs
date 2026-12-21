mod github;
mod template;

use anyhow::Result;
use chrono::NaiveDate;
use clap::Parser;
use github::GitHubClient;
use std::collections::{HashMap, HashSet};
use std::fs;

#[derive(Parser)]
#[command(name = "gh-readme-gen", about = "Generate a GitHub profile README")]
struct Cli {
    /// GitHub username
    username: String,

    /// GitHub personal access token (optional, increases rate limit)
    #[arg(short, long, env = "GITHUB_TOKEN")]
    token: Option<String>,

    /// Output file (defaults to stdout)
    #[arg(short, long)]
    output: Option<String>,

    /// Push the generated README to {username}/{username} on GitHub (requires --token)
    #[arg(short, long)]
    push: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    // An empty --token / GITHUB_TOKEN (e.g. an unset CI secret) is no token at all;
    // sending an empty Authorization header makes the API answer 401.
    let token = cli.token.filter(|t| !t.trim().is_empty());
    let cutoff_days: i64 = if token.is_some() { 180 } else { 90 };
    let client = GitHubClient::new(token)?;

    eprintln!("Fetching profile for {}...", cli.username);
    let (user, repos, events) = tokio::try_join!(
        client.get_user(&cli.username),
        client.get_repos(&cli.username),
        client.get_events(&cli.username, cutoff_days),
    )?;
    eprintln!("Fetched {} repos, {} events.", repos.len(), events.len());

    // Build daily contribution map.
    // With a token: use GraphQL contribution calendar (accurate, full history).
    // Without: count push events per day from the Events API (best effort).
    // The same query gives commits per language; without it the chart counts repos.
    let (daily, languages) = if client.has_token() {
        eprintln!("Fetching contribution calendar...");
        match client
            .get_contribution_calendar(&cli.username, cutoff_days)
            .await
        {
            Ok((daily, counts)) => (
                daily,
                Some(template::Languages {
                    counts,
                    days: cutoff_days,
                }),
            ),
            Err(e) => {
                eprintln!("Warning: GraphQL failed ({e}), falling back to events.");
                (events_to_daily(&events), None)
            }
        }
    } else {
        (events_to_daily(&events), None)
    };

    // Fetch full PR titles (Events API only gives a truncated PR object)
    let pr_pairs: HashSet<(String, u64)> = events
        .iter()
        .filter(|e| e.kind == "PullRequestEvent")
        .filter_map(|e| {
            let number = e.payload.get("number").and_then(|v| v.as_u64())?;
            Some((e.repo.name.clone(), number))
        })
        .collect();

    let mut pr_titles: HashMap<String, String> = HashMap::new();
    for (repo, number) in &pr_pairs {
        if let Ok(title) = client.get_pr_title(repo, *number).await {
            pr_titles.insert(format!("{repo}#{number}"), title);
        }
    }

    let sections = template::render(
        &user,
        &repos,
        &events,
        &daily,
        cutoff_days,
        &pr_titles,
        languages.as_ref(),
    );

    // A README with markers keeps everything outside them; otherwise write it whole.
    // With --push, stop on a failed read: writing the README whole would drop the
    // hand-written parts. Without it, nothing is overwritten, so warn and go on.
    let current = match client.get_readme(&cli.username).await {
        Ok(c) => c,
        Err(e) if !cli.push => {
            eprintln!("Warning: could not read the current README ({e}), writing it whole.");
            None
        }
        Err(e) => return Err(e.context("reading the current README before --push")),
    };
    let filled = match current.as_deref() {
        Some(c) => template::fill(c, &sections)?,
        None => None,
    };
    let readme = match filled {
        Some(filled) => {
            eprintln!("Filling the marked sections of the current README.");
            filled
        }
        None => template::assemble(&sections),
    };

    match cli.output {
        Some(path) => {
            fs::write(&path, &readme)?;
            eprintln!("Written to {path}");
        }
        None => print!("{readme}"),
    }

    if cli.push {
        eprintln!("Pushing README to github.com/{0}/{0}...", cli.username);
        let url = client.push_readme(&cli.username, &readme).await?;
        eprintln!("Done! {url}");
    }

    Ok(())
}

fn events_to_daily(events: &[github::Event]) -> HashMap<NaiveDate, u32> {
    let mut daily: HashMap<NaiveDate, u32> = HashMap::new();
    for e in events {
        if e.kind == "PushEvent" {
            *daily.entry(e.created_at.date_naive()).or_default() += 1;
        }
    }
    daily
}
