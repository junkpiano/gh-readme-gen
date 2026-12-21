use crate::github::{Event, Repo, User};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use std::collections::{HashMap, HashSet};

/// Languages to chart: commit counts per language when they could be fetched
/// (with the window in days), otherwise `None` and the chart counts non-fork repos.
pub struct Languages {
    pub counts: Vec<(String, u32)>,
    pub days: i64,
}

/// Renders the README as named sections, in order. `assemble` joins them for a
/// plain README; `fill` writes them between markers of an existing one.
pub fn render(
    user: &User,
    repos: &[Repo],
    events: &[Event],
    daily: &HashMap<NaiveDate, u32>,
    cutoff_days: i64,
    pr_titles: &HashMap<String, String>,
    languages: Option<&Languages>,
) -> Vec<(&'static str, String)> {
    let mut sections = Vec::new();

    // Header
    let mut md = String::new();
    let display_name = user.name.as_deref().unwrap_or(&user.login);
    md.push_str(&format!("# Hi, I'm {display_name} 👋\n\n"));

    if let Some(bio) = &user.bio {
        md.push_str(&format!("{bio}\n\n"));
    }

    // Badges row
    md.push_str(&badges(user));
    md.push('\n');

    // About section
    md.push_str("## About Me\n\n");
    if let Some(loc) = &user.location {
        md.push_str(&format!("- 📍 {loc}\n"));
    }
    if let Some(blog) = &user.blog
        && !blog.is_empty()
    {
        md.push_str(&format!("- 🌐 [{blog}]({blog})\n"));
    }
    if let Some(twitter) = &user.twitter_username {
        md.push_str(&format!(
            "- 🐦 [@{twitter}](https://twitter.com/{twitter})\n"
        ));
    }
    md.push_str(&format!(
        "- 🐙 [github.com/{}]({})\n",
        user.login, user.html_url
    ));
    sections.push(("header", md));

    // Commit streak
    let streak = commit_streak(daily);
    let fmt_range = |s: Option<NaiveDate>, e: Option<NaiveDate>| match (s, e) {
        (Some(s), Some(e)) if s == e => format!("{}", s.format("%b %d")),
        (Some(s), Some(e)) => format!("{} ~ {}", s.format("%b %d"), e.format("%b %d")),
        _ => String::new(),
    };
    let cur_range = fmt_range(streak.current_start, streak.current_end);
    let lng_range = fmt_range(streak.longest_start, streak.longest_end);
    let mut md = String::from("## Commit Streak\n\n");
    md.push_str(&format!(
        "| 🔥 Current Streak | 🏆 Longest Streak | 📦 Public Repos |\n|-------------------|-------------------|-----------------|\n| **{} days** {} | **{} days** {} | **{}** |\n\n",
        streak.current, cur_range, streak.longest, lng_range, user.public_repos
    ));
    if cutoff_days > 90 {
        md.push_str(&format!(
            "> *Based on GitHub contribution calendar — last {cutoff_days} days*\n"
        ));
    } else {
        md.push_str(&format!(
            "> *Based on public push events — last {cutoff_days} days*\n"
        ));
    }
    sections.push(("streak", md));

    // Latest activity
    let activities = latest_activities(events, 10, pr_titles);
    if !activities.is_empty() {
        let mut md = String::from("## Recent Activity\n\n");
        for line in &activities {
            md.push_str(&format!("- {line}\n"));
        }
        sections.push(("activity", md));
    }

    // Top repos (non-forks, sorted by stars, top 6)
    let top: Vec<&Repo> = {
        let mut v: Vec<&Repo> = repos.iter().filter(|r| !r.fork).collect();
        v.sort_by_key(|r| std::cmp::Reverse(r.stargazers_count));
        v.truncate(6);
        v
    };

    if !top.is_empty() {
        let mut md = String::from("## Top Projects\n\n");
        for repo in &top {
            let desc = repo.description.as_deref().unwrap_or("No description");
            let lang = repo
                .language
                .as_deref()
                .map(|l| format!(" `{l}`"))
                .unwrap_or_default();
            md.push_str(&format!(
                "### [{}]({}){lang}\n{desc}  \n⭐ {} · 🍴 {}\n\n",
                repo.name, repo.html_url, repo.stargazers_count, repo.forks_count
            ));
        }
        sections.push(("projects", md.trim_end().to_string() + "\n"));
    }

    // Languages bar chart: by commits when known, else by non-fork repo count
    let (counts, note) = match languages.filter(|l| !l.counts.is_empty()) {
        Some(l) => (
            l.counts.clone(),
            format!("> *By commits — last {} days*\n", l.days),
        ),
        None => {
            let mut counts: HashMap<String, u32> = HashMap::new();
            for lang in repos
                .iter()
                .filter(|r| !r.fork)
                .filter_map(|r| r.language.clone())
            {
                *counts.entry(lang).or_default() += 1;
            }
            (
                counts.into_iter().collect(),
                "> *By number of repositories*\n".to_string(),
            )
        }
    };
    let lang_chart = language_chart(counts);
    if !lang_chart.is_empty() {
        sections.push((
            "languages",
            format!("## Languages\n\n```\n{lang_chart}```\n\n{note}"),
        ));
    }

    sections.push((
        "footer",
        "---\n*Generated by [gh-readme-gen](https://github.com/junkpiano/gh-readme-gen)*\n"
            .to_string(),
    ));

    sections
}

/// The whole README: every section, separated by a blank line.
pub fn assemble(sections: &[(&str, String)]) -> String {
    sections
        .iter()
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Fills an existing README that has markers: the text between
/// `<!-- gh-readme-gen:NAME:start -->` and `<!-- gh-readme-gen:NAME:end -->` is
/// replaced by section NAME, and everything outside the markers is kept as written.
/// The README is scanned once, so marker-like text inside generated sections is
/// never treated as a marker, and repeated pairs are all filled. A section that
/// isn't rendered this time (e.g. no recent activity) leaves its markers empty.
///
/// `Ok(None)`: no markers, the caller writes the whole README.
/// `Err`: marker text but no complete pair (a typo or a missing end), so nothing
/// would be updated; better to fail the run than to report success.
pub fn fill(base: &str, sections: &[(&str, String)]) -> anyhow::Result<Option<String>> {
    const PREFIX: &str = "<!-- gh-readme-gen:";
    const NAMES: [&str; 6] = [
        "header",
        "streak",
        "activity",
        "projects",
        "languages",
        "footer",
    ];
    if !base.contains(PREFIX) {
        return Ok(None);
    }
    let mut out = String::new();
    let mut rest = base;
    let mut filled = false;
    while let Some(i) = rest.find(PREFIX) {
        let after = &rest[i + PREFIX.len()..];
        let pair = NAMES.iter().find_map(|name| {
            let start = format!("{name}:start -->");
            let end = format!("{PREFIX}{name}:end -->");
            let body_from = after.strip_prefix(&start)?;
            let e = body_from.find(&end)?;
            Some((name, body_from, e, end.len()))
        });
        match pair {
            Some((name, body_from, e, end_len)) => {
                let body = sections
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, b)| b.as_str())
                    .unwrap_or("");
                let start_len = rest.len() - body_from.len();
                out.push_str(&rest[..start_len]);
                out.push('\n');
                out.push_str(body);
                out.push_str(&body_from[e..e + end_len]);
                rest = &body_from[e + end_len..];
                filled = true;
            }
            None => {
                // End markers of filled pairs are consumed above, so this is a stray.
                let line = after.lines().next().unwrap_or("");
                eprintln!("Warning: ignoring incomplete or unknown marker {PREFIX}{line}");
                out.push_str(&rest[..i + PREFIX.len()]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    if !filled {
        anyhow::bail!(
            "the README mentions {PREFIX} but has no complete start/end pair for any of: {}",
            NAMES.join(", ")
        );
    }
    Ok(Some(out))
}

// ---------- streak ----------

struct Streak {
    current: u32,
    current_start: Option<NaiveDate>,
    current_end: Option<NaiveDate>,
    longest: u32,
    longest_start: Option<NaiveDate>,
    longest_end: Option<NaiveDate>,
}

fn commit_streak(daily: &HashMap<NaiveDate, u32>) -> Streak {
    let push_dates: HashSet<NaiveDate> = daily
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(d, _)| *d)
        .collect();

    if push_dates.is_empty() {
        return Streak {
            current: 0,
            current_start: None,
            current_end: None,
            longest: 0,
            longest_start: None,
            longest_end: None,
        };
    }

    let today = Utc::now().date_naive();

    // Current streak — walk backwards from today (allow yesterday as start)
    let (current, current_start, current_end) = {
        let mut day = today;
        if !push_dates.contains(&day) {
            day -= Duration::days(1);
        }
        let end = if push_dates.contains(&day) {
            Some(day)
        } else {
            None
        };
        let mut count = 0u32;
        while push_dates.contains(&day) {
            count += 1;
            day -= Duration::days(1);
        }
        let start = if count > 0 {
            Some(day + Duration::days(1))
        } else {
            None
        };
        (count, start, end)
    };

    // Longest streak over all available dates
    let mut sorted: Vec<NaiveDate> = push_dates.into_iter().collect();
    sorted.sort();

    let mut longest = 1u32;
    let mut longest_start = sorted.first().copied();
    let mut longest_end = sorted.first().copied();
    let mut run = 1u32;
    let mut run_start = sorted.first().copied();

    for w in sorted.windows(2) {
        if w[1] - w[0] == Duration::days(1) {
            run += 1;
            if run > longest {
                longest = run;
                longest_start = run_start;
                longest_end = Some(w[1]);
            }
        } else {
            run = 1;
            run_start = Some(w[1]);
        }
    }
    // current streak may exceed the data window
    if current > longest {
        longest = current;
        longest_start = current_start;
        longest_end = current_end;
    }

    Streak {
        current,
        current_start,
        current_end,
        longest,
        longest_start,
        longest_end,
    }
}

// ---------- activity feed ----------

fn latest_activities(
    events: &[Event],
    limit: usize,
    pr_titles: &HashMap<String, String>,
) -> Vec<String> {
    // Events come newest first. A PR or issue appears once, in its latest state
    // ("merged" hides "opened"); other events once per (kind, repo).
    let mut seen = HashSet::new();
    events
        .iter()
        .filter_map(|e| {
            let number = match e.kind.as_str() {
                "PullRequestEvent" => e.payload.get("number"),
                "IssuesEvent" => e.payload.pointer("/issue/number"),
                _ => None,
            };
            let key = match number.and_then(|v| v.as_u64()) {
                Some(n) => format!("{}#{n}", e.repo.name),
                None => format!("{}:{}", e.kind, e.repo.name),
            };
            if seen.contains(&key) {
                return None;
            }
            let line = describe_event(e, pr_titles)?;
            seen.insert(key);
            Some(line)
        })
        .take(limit)
        .collect()
}

fn describe_event(event: &Event, pr_titles: &HashMap<String, String>) -> Option<String> {
    let repo = &event.repo.name;
    let when = format_relative(event.created_at);
    let line = match event.kind.as_str() {
        "PushEvent" => {
            // `size` is the authoritative commit count; `commits` array may be truncated
            let n = event
                .payload
                .get("size")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            if n == 0 {
                return None;
            }
            let msg = event
                .payload
                .get("commits")
                .and_then(|c| c.as_array())
                .and_then(|a| a.first())
                .and_then(|c| c.get("message"))
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            if msg.is_empty() {
                format!("🔨 Pushed {n} commit(s) to `{repo}` ({when})")
            } else {
                format!("🔨 Pushed {n} commit(s) to `{repo}`: *{msg}* ({when})")
            }
        }
        "CreateEvent" => {
            let ref_type = event
                .payload
                .get("ref_type")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if ref_type != "repository" {
                return None;
            }
            // strip "username/" prefix — the user is already known
            let short = repo.split_once('/').map(|(_, r)| r).unwrap_or(repo);
            format!("🆕 Created repository `{short}` ({when})")
        }
        "PullRequestEvent" => {
            let action = event
                .payload
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("updated");
            // Only surface opened/closed/merged — skip "synchronize" etc.
            if !matches!(action, "opened" | "closed" | "merged") {
                return None;
            }
            let pr = event.payload.get("pull_request");
            let number = event
                .payload
                .get("number")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let key = format!("{}#{number}", event.repo.name);
            let title = pr_titles
                .get(&key)
                .map(|s| s.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("untitled");
            let merged = pr
                .and_then(|pr| pr.get("merged"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let url = pr
                .and_then(|pr| pr.get("html_url"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("https://github.com/{repo}/pull/{number}"));
            let verb = if merged { "merged" } else { action };
            format!("🔀 {verb} PR in `{repo}`: [{title}]({url}) ({when})")
        }
        "IssuesEvent" => {
            let action = event
                .payload
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("updated");
            if !matches!(action, "opened" | "closed") {
                return None;
            }
            let issue = event.payload.get("issue");
            let title = issue
                .and_then(|i| i.get("title"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let number = issue
                .and_then(|i| i.get("number"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let url = issue
                .and_then(|i| i.get("html_url"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("https://github.com/{repo}/issues/{number}"));
            format!("🐛 {action} issue in `{repo}`: [{title}]({url}) ({when})")
        }
        "ForkEvent" => format!("🍴 Forked `{repo}` ({when})"),
        "ReleaseEvent" => {
            let tag = event
                .payload
                .get("release")
                .and_then(|r| r.get("tag_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if tag.is_empty() {
                return None;
            }
            format!("🚀 Released `{tag}` in `{repo}` ({when})")
        }
        // WatchEvent (star) and other low-signal events are skipped
        _ => return None,
    };
    Some(line)
}

fn format_relative(dt: DateTime<Utc>) -> String {
    dt.format("%Y %b %d").to_string()
}

// ---------- helpers ----------

fn badges(user: &User) -> String {
    let login = &user.login;
    format!(
        "[![GitHub followers](https://img.shields.io/github/followers/{login}?style=social)](https://github.com/{login}) \
         [![GitHub stars](https://img.shields.io/github/stars/{login}?style=social)](https://github.com/{login})\n"
    )
}

fn language_chart(mut pairs: Vec<(String, u32)>) -> String {
    const BAR_WIDTH: usize = 24;

    let total: u32 = pairs.iter().map(|p| p.1).sum();
    if total == 0 {
        return String::new();
    }

    // Largest first; ties by name so the chart doesn't reshuffle between runs.
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let others: u32 = pairs.drain(pairs.len().min(10)..).map(|(_, n)| n).sum();
    if others > 0 {
        pairs.push(("Others".to_string(), others));
    }

    // Pad language names to the same width for alignment
    let name_width = pairs.iter().map(|(l, _)| l.len()).max().unwrap_or(0);

    let mut out = String::new();
    for (lang, n) in &pairs {
        let pct = (*n as f32 / total as f32 * 100.0).round() as usize;
        let filled = (pct * BAR_WIDTH / 100).max(if pct > 0 { 1 } else { 0 });
        let empty = BAR_WIDTH - filled;
        let bar: String = "█".repeat(filled) + &"░".repeat(empty);
        out.push_str(&format!(
            "{:<width$}  {}  {:>3}%\n",
            lang,
            bar,
            pct,
            width = name_width
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sections() -> Vec<(&'static str, String)> {
        vec![
            ("streak", "## Commit Streak\n".to_string()),
            ("languages", "## Languages\n".to_string()),
        ]
    }

    #[test]
    fn fill_replaces_only_marked_sections() {
        let base = "# Me\n\nHand-written.\n\n<!-- gh-readme-gen:languages:start -->\nold\n<!-- gh-readme-gen:languages:end -->\n\nBye\n";
        let out = fill(base, &sections()).unwrap().unwrap();
        assert_eq!(
            out,
            "# Me\n\nHand-written.\n\n<!-- gh-readme-gen:languages:start -->\n## Languages\n<!-- gh-readme-gen:languages:end -->\n\nBye\n"
        );
        // Filling again gives the same text.
        assert_eq!(fill(&out, &sections()).unwrap().unwrap(), out);
    }

    #[test]
    fn fill_without_markers_or_with_missing_section() {
        assert_eq!(fill("# plain\n", &sections()).unwrap(), None);
        let base =
            "<!-- gh-readme-gen:activity:start -->\nold\n<!-- gh-readme-gen:activity:end -->";
        assert_eq!(
            fill(base, &sections()).unwrap().unwrap(),
            "<!-- gh-readme-gen:activity:start -->\n<!-- gh-readme-gen:activity:end -->"
        );
    }

    #[test]
    fn fill_fails_on_broken_markers() {
        // Missing end, misspelled name: nothing would be updated.
        assert!(fill("<!-- gh-readme-gen:streak:start -->\nold\n", &sections()).is_err());
        assert!(
            fill(
                "<!-- gh-readme-gen:langs:start -->\n<!-- gh-readme-gen:langs:end -->",
                &sections()
            )
            .is_err()
        );
    }

    #[test]
    fn fill_scans_once_and_fills_every_pair() {
        // A section body that contains marker text is not filled again.
        let tricky = vec![(
            "streak",
            "<!-- gh-readme-gen:languages:start -->x<!-- gh-readme-gen:languages:end -->\n"
                .to_string(),
        )];
        let base = "<!-- gh-readme-gen:streak:start --><!-- gh-readme-gen:streak:end -->";
        assert_eq!(
            fill(base, &tricky).unwrap().unwrap(),
            "<!-- gh-readme-gen:streak:start -->\n<!-- gh-readme-gen:languages:start -->x<!-- gh-readme-gen:languages:end -->\n<!-- gh-readme-gen:streak:end -->"
        );
        let two = "<!-- gh-readme-gen:streak:start -->a<!-- gh-readme-gen:streak:end -->|<!-- gh-readme-gen:streak:start -->b<!-- gh-readme-gen:streak:end -->";
        assert_eq!(
            fill(two, &sections()).unwrap().unwrap(),
            "<!-- gh-readme-gen:streak:start -->\n## Commit Streak\n<!-- gh-readme-gen:streak:end -->|<!-- gh-readme-gen:streak:start -->\n## Commit Streak\n<!-- gh-readme-gen:streak:end -->"
        );
    }

    fn event(kind: &str, repo: &str, payload: serde_json::Value, day: u32) -> Event {
        serde_json::from_value(serde_json::json!({
            "type": kind,
            "repo": {"name": repo},
            "created_at": format!("2026-12-{day:02}T00:00:00Z"),
            "payload": payload,
        }))
        .unwrap()
    }

    #[test]
    fn activity_shows_each_pr_and_issue_once_in_latest_state() {
        let pr = |action: &str, merged: bool| serde_json::json!({"action": action, "number": 7, "pull_request": {"merged": merged}});
        let issue = |action: &str, n: u64| serde_json::json!({"action": action, "issue": {"number": n, "title": "t"}});
        let events = vec![
            event("PullRequestEvent", "a/b", pr("closed", true), 3),
            event("IssuesEvent", "a/b", issue("closed", 1), 2),
            event("IssuesEvent", "a/b", issue("opened", 2), 2),
            event("PullRequestEvent", "a/b", pr("opened", false), 1),
            event("IssuesEvent", "a/b", issue("opened", 1), 1),
        ];
        let lines = latest_activities(&events, 10, &HashMap::new());
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].starts_with("🔀 merged PR"));
        assert!(lines[1].starts_with("🐛 closed issue"));
        assert!(lines[2].starts_with("🐛 opened issue"));
    }

    #[test]
    fn language_chart_handles_few_languages_and_ties() {
        let chart = language_chart(vec![("Rust".into(), 3), ("Go".into(), 1), ("C".into(), 1)]);
        assert_eq!(
            chart.lines().map(|l| &l[..4]).collect::<Vec<_>>(),
            ["Rust", "C   ", "Go  "]
        );
    }
}
