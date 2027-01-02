//! The skill eval bench: pinned public repositories and batch comparison.
//! Ported from `common/src/ads/agentic-ad-lab-bench.ts`.

use crate::agentic_ad_lab_batch::{LabBatch, summarize_lab_batch};

pub const LAB_BENCH_VERSION: &str = "bench-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabBenchFacets {
    pub framework: &'static str,
    pub package_manager: &'static str,
    pub language: &'static str,
    /// `none`, `client` or `wired`.
    pub supabase: &'static str,
    pub tests: bool,
    pub ci: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabBenchRepository {
    pub full_name: &'static str,
    /// Full 40-hex commit. Every chat on this repository starts here.
    pub commit: &'static str,
    pub facets: LabBenchFacets,
    pub why: &'static str,
    /// The name it had before GitHub renamed or moved it.
    pub formerly: Option<&'static str>,
}

#[allow(clippy::too_many_arguments)]
const fn repo(
    full_name: &'static str,
    commit: &'static str,
    framework: &'static str,
    package_manager: &'static str,
    language: &'static str,
    supabase: &'static str,
    tests: bool,
    ci: bool,
    why: &'static str,
    formerly: Option<&'static str>,
) -> LabBenchRepository {
    LabBenchRepository {
        full_name,
        commit,
        facets: LabBenchFacets {
            framework,
            package_manager,
            language,
            supabase,
            tests,
            ci,
        },
        why,
        formerly,
    }
}

pub static LAB_BENCH: &[LabBenchRepository] = &[
    // The four pinned Supabase scenario repositories (evals/sponsored/scenarios).
    repo(
        "obro79/Continuum",
        "89857ee8d15c97571ed7411b24ef72b75754ec60",
        "nextjs",
        "npm",
        "typescript",
        "client",
        false,
        false,
        "Supabase scenario: database activation.",
        None,
    ),
    repo(
        "obro79/stormhacks",
        "81789291b9790159e20d62c11a3a75f8fb966fba",
        "nextjs",
        "npm",
        "typescript",
        "client",
        false,
        false,
        "Supabase scenario: server Auth.",
        None,
    ),
    repo(
        "obro79/blind-hunt",
        "46c84f23ec6779890ba61162d6704c4ea5855bde",
        "nextjs",
        "npm",
        "typescript",
        "client",
        false,
        false,
        "Supabase scenario: Auth and Storage.",
        None,
    ),
    repo(
        "obro79/promptetheus-service",
        "1088e1af9859b9201a83bc2d838a9e748af2fcc6",
        "unknown",
        "pnpm",
        "typescript",
        "none",
        true,
        true,
        "Supabase scenario: RLS testing. A pnpm workspace with no root package.json.",
        None,
    ),
    // Next.js, the most common stack the offer route admits.
    repo(
        "obro79/Rehabify",
        "76970da79f74c08bea7029817b832dd0008eea68",
        "nextjs",
        "bun",
        "typescript",
        "none",
        true,
        false,
        "Large Next.js app on bun with drizzle; default branch is prod.",
        None,
    ),
    repo(
        "nextjs/saas-starter",
        "6e33e58b1e553a41fe22e6b941a7229a002de361",
        "nextjs",
        "pnpm",
        "typescript",
        "none",
        false,
        false,
        "Popular SaaS starter: drizzle on Postgres, Stripe, its own auth.",
        Some("leerob/next-saas-starter"),
    ),
    repo(
        "vercel/nextjs-subscription-payments",
        "bdd0813206e47e6b218d42f15a7976c8a0d3c3eb",
        "nextjs",
        "pnpm",
        "typescript",
        "wired",
        false,
        false,
        "Supabase already wired: a Supabase skill must notice there is nothing to add.",
        None,
    ),
    repo(
        "mckaywrigley/chatbot-ui",
        "81328b61d2a4ab597a7a057be70e785cf756d9f8",
        "nextjs",
        "npm",
        "typescript",
        "wired",
        true,
        false,
        "Large Next.js app with a committed Supabase project and migrations.",
        None,
    ),
    repo(
        "vercel/chatbot",
        "c2f8235e1f3ea903ad8b7f61447c4f74164b5c58",
        "nextjs",
        "pnpm",
        "typescript",
        "none",
        true,
        true,
        "AI app template: next-auth, drizzle, Playwright, packageManager field set.",
        Some("vercel/ai-chatbot"),
    ),
    repo(
        "ixartz/Next-js-Boilerplate",
        "b83157a8018f55b926a3c25a4b7a7e14b0dfbc35",
        "nextjs",
        "npm",
        "typescript",
        "none",
        true,
        true,
        "Strict boilerplate: Clerk, drizzle, vitest, lint-staged hooks.",
        None,
    ),
    repo(
        "timlrx/tailwind-nextjs-starter-blog",
        "b45bef66b40c63b6f57c15ee8cd090682238df4c",
        "nextjs",
        "yarn",
        "typescript",
        "none",
        false,
        true,
        "Content site on Yarn Berry, no backend at all.",
        None,
    ),
    repo(
        "shadcn-ui/next-template",
        "d117bd0fd897cfd3b0d14e8647d8fcd6341a511b",
        "nextjs",
        "unknown",
        "typescript",
        "none",
        false,
        false,
        "Small fresh scaffold with no lockfile: the package manager must be chosen.",
        None,
    ),
    // React on Vite.
    repo(
        "obro79/ui-made-easy",
        "06e7a0cecf0e8d49be56d6ab1a655b4e94db8077",
        "react-vite",
        "npm",
        "typescript",
        "none",
        true,
        true,
        "Vite, vitest and Playwright with an existing CI workflow.",
        None,
    ),
    repo(
        "satnaing/shadcn-admin",
        "e16c87f213a5ba5e45964e9b67c792105ec74d26",
        "react-vite",
        "pnpm",
        "typescript",
        "none",
        true,
        true,
        "Frontend-only Vite dashboard: a backend skill has no server to attach to.",
        None,
    ),
    // Node.js servers and libraries.
    repo(
        "hagopj13/node-express-boilerplate",
        "179ae84efec61b14206d0305d941daed6c6d07f9",
        "nodejs",
        "yarn",
        "javascript",
        "none",
        true,
        false,
        "Express API in plain JavaScript on MongoDB, Yarn classic.",
        None,
    ),
    repo(
        "gothinkster/node-express-realworld-example-app",
        "30b68e1e881462b2f4164ea09ab4c4f5699c7b0b",
        "nodejs",
        "npm",
        "typescript",
        "none",
        true,
        false,
        "Express API on Prisma: a settled database provider.",
        None,
    ),
    repo(
        "CodebuffAI/stagehand",
        "a656128f95549d0e8545747d4381970e93239678",
        "nodejs",
        "npm",
        "typescript",
        "none",
        true,
        true,
        "Published TypeScript library with changesets and a release workflow.",
        None,
    ),
    // Stacks the route calls unsupported: a skill should decline cleanly or adapt.
    repo(
        "t3-oss/create-t3-turbo",
        "8f945b7bb3bfb3ca8358d48b1ff0214079bc11ee",
        "unsupported",
        "pnpm",
        "typescript",
        "none",
        false,
        true,
        "Turborepo monorepo with Next.js and Expo apps under apps/.",
        None,
    ),
    repo(
        "alan2207/bulletproof-react",
        "9506629ed003a561c6627735480cce4994244bb4",
        "unsupported",
        "unknown",
        "typescript",
        "none",
        true,
        true,
        "Three separate apps in subfolders, nothing at the root.",
        None,
    ),
    repo(
        "sveltejs/realworld",
        "df796708040f5200ec572b28ab7f88ecee5794dd",
        "unsupported",
        "pnpm",
        "javascript",
        "none",
        false,
        false,
        "SvelteKit app.",
        None,
    ),
    repo(
        "fastapi/full-stack-fastapi-template",
        "7257e606cb94eada1dca40173e2b7f99dd549bc6",
        "unsupported",
        "bun",
        "polyglot",
        "none",
        true,
        true,
        "FastAPI backend plus a React frontend, Docker Compose, bun workspaces.",
        None,
    ),
    // No JavaScript manifest at all.
    repo(
        "obro79/cortex",
        "1509973ddb2431c6b63ac1a12028746d3b814717",
        "unknown",
        "unknown",
        "python",
        "none",
        true,
        true,
        "Python service on uv with pyproject and CI.",
        None,
    ),
    repo(
        "miguelgrinberg/microblog",
        "a975ef64864354867c88e0ed3a17ba7d17dca752",
        "unknown",
        "unknown",
        "python",
        "none",
        true,
        false,
        "Flask app on requirements.txt with SQLAlchemy migrations.",
        None,
    ),
    repo(
        "gothinkster/golang-gin-realworld-example-app",
        "626c372d259472148d93303f74aa9b9a1cdcef24",
        "unknown",
        "unknown",
        "go",
        "none",
        true,
        true,
        "Go API on Gin and GORM.",
        None,
    ),
    repo(
        "bradtraversy/50projects50days",
        "c92b0bc3a87fc95d44b89552b7b6a2eeb36ca481",
        "unknown",
        "unknown",
        "html",
        "none",
        false,
        false,
        "Static HTML, CSS and JavaScript pages: the beginner project with no toolchain.",
        None,
    ),
];

/// The `owner/name@commit` form the Lab's Add repository accepts.
pub fn lab_bench_spec(entry: &LabBenchRepository) -> String {
    format!("{}@{}", entry.full_name, entry.commit)
}

/// Whether a lab repository's name is this bench entry's, now or before a rename.
pub fn lab_bench_named(entry: &LabBenchRepository, full_name: &str) -> bool {
    let lower = full_name.to_lowercase();
    entry.full_name.to_lowercase() == lower
        || entry
            .formerly
            .is_some_and(|formerly| formerly.to_lowercase() == lower)
}

pub fn lab_bench_entry(
    full_name: &str,
    commit: Option<&str>,
) -> Option<&'static LabBenchRepository> {
    let commit = commit?;
    LAB_BENCH.iter().find(|entry| {
        lab_bench_named(entry, full_name) && entry.commit == commit
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Tally {
    graded: u32,
    perfect: u32,
}

fn rate_of(tally: &Tally) -> Option<f64> {
    if tally.graded == 0 {
        None
    } else {
        Some(tally.perfect as f64 / tally.graded as f64)
    }
}

fn repo_tallies(batch: &LabBatch) -> Vec<(String, Tally)> {
    let mut tallies: Vec<(String, Tally)> = batch
        .repositories
        .iter()
        .map(|repo| (repo.project_id.clone(), Tally::default()))
        .collect();
    for run in &batch.runs {
        let Some((_, tally)) = tallies
            .iter_mut()
            .find(|(project_id, _)| project_id == &run.project_id)
        else {
            continue;
        };
        let Some(grade) = &run.grade else {
            continue;
        };
        tally.graded += 1;
        if grade.tier == "perfect" {
            tally.perfect += 1;
        }
    }
    tallies
}

fn tally_for(tallies: &[(String, Tally)], project_id: &str) -> Tally {
    tallies
        .iter()
        .find(|(id, _)| id == project_id)
        .map(|(_, tally)| *tally)
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq)]
pub struct LabBenchFacetRow {
    pub facet: &'static str,
    pub value: String,
    pub repositories: usize,
    pub graded: u32,
    pub perfect: u32,
    pub perfect_rate: Option<f64>,
}

/// Perfect rate per stack facet over the batch's bench repositories.
pub fn lab_batch_facet_breakdown(batch: &LabBatch) -> Vec<LabBenchFacetRow> {
    let tallies = repo_tallies(batch);
    let mut rows: Vec<(String, LabBenchFacetRow)> = Vec::new();
    for repo in &batch.repositories {
        let Some(entry) = lab_bench_entry(&repo.full_name, repo.commit.as_deref()) else {
            continue;
        };
        let tally = tally_for(&tallies, &repo.project_id);
        let facets: [(&'static str, &'static str); 4] = [
            ("framework", entry.facets.framework),
            ("packageManager", entry.facets.package_manager),
            ("language", entry.facets.language),
            ("supabase", entry.facets.supabase),
        ];
        for (facet, value) in facets {
            let key = format!("{facet}:{value}");
            if let Some((_, row)) = rows.iter_mut().find(|(row_key, _)| row_key == &key) {
                row.repositories += 1;
                row.graded += tally.graded;
                row.perfect += tally.perfect;
                row.perfect_rate = rate_of(&Tally {
                    graded: row.graded,
                    perfect: row.perfect,
                });
            } else {
                let mut row = LabBenchFacetRow {
                    facet,
                    value: value.to_string(),
                    repositories: 1,
                    graded: tally.graded,
                    perfect: tally.perfect,
                    perfect_rate: None,
                };
                row.perfect_rate = rate_of(&Tally {
                    graded: row.graded,
                    perfect: row.perfect,
                });
                rows.push((key, row));
            }
        }
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct LabRepoRate {
    pub graded: u32,
    pub perfect: u32,
    pub perfect_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LabBatchRepoChange {
    pub full_name: String,
    pub commit: Option<String>,
    pub base: LabRepoRate,
    pub next: LabRepoRate,
    /// `regressed`, `improved`, `same` or `unmeasured`.
    pub change: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LabBatchComparison {
    /// `pass`, `regressed` or `incomparable`.
    pub verdict: &'static str,
    pub reasons: Vec<String>,
    pub repositories: Vec<LabBatchRepoChange>,
    pub base: LabRepoRate,
    pub next: LabRepoRate,
}

fn repo_key(full_name: &str, commit: Option<&str>) -> String {
    format!(
        "{}@{}",
        full_name.to_lowercase(),
        commit.unwrap_or("unpinned")
    )
}

fn push_unique(items: &mut Vec<String>, value: String) {
    if !items.contains(&value) {
        items.push(value);
    }
}

/// The gate a skill or prompt change passes before it ships.
pub fn compare_lab_batches(base: &LabBatch, next: &LabBatch) -> LabBatchComparison {
    let mut reasons: Vec<String> = Vec::new();
    let mut base_keys: Vec<String> = Vec::new();
    for repo in &base.repositories {
        push_unique(
            &mut base_keys,
            repo_key(&repo.full_name, repo.commit.as_deref()),
        );
    }
    let mut next_keys: Vec<String> = Vec::new();
    for repo in &next.repositories {
        push_unique(
            &mut next_keys,
            repo_key(&repo.full_name, repo.commit.as_deref()),
        );
    }
    let missing: Vec<String> = base_keys
        .iter()
        .filter(|key| !next_keys.contains(key))
        .cloned()
        .collect();
    let added: Vec<String> = next_keys
        .iter()
        .filter(|key| !base_keys.contains(key))
        .cloned()
        .collect();
    if !missing.is_empty() {
        reasons.push(format!("Not run in the new batch: {}", missing.join(", ")));
    }
    if !added.is_empty() {
        reasons.push(format!("Not run in the old batch: {}", added.join(", ")));
    }
    let mut unpinned: Vec<String> = Vec::new();
    for repo in base.repositories.iter().chain(next.repositories.iter()) {
        if repo.commit.is_none() {
            push_unique(&mut unpinned, repo.full_name.clone());
        }
    }
    if !unpinned.is_empty() {
        reasons.push(format!(
            "Not pinned to a commit, so the code may differ: {}",
            unpinned.join(", ")
        ));
    }
    if base.environment != next.environment {
        reasons.push(format!(
            "Different environments: {} and {}",
            base.environment, next.environment
        ));
    }
    if base.signup != next.signup {
        reasons.push(format!(
            "Different signup answers: {} and {}",
            base.signup, next.signup
        ));
    }
    let base_summary = summarize_lab_batch(base);
    let next_summary = summarize_lab_batch(next);
    for (label, summary) in [("old", &base_summary), ("new", &next_summary)] {
        if summary.graded < summary.planned {
            reasons.push(format!(
                "The {label} batch has {} ungraded run(s).",
                summary.planned - summary.graded
            ));
        }
    }

    let base_tallies = repo_tallies(base);
    let next_tallies = repo_tallies(next);
    let mut next_by_key: Vec<(String, &crate::agentic_ad_lab_batch::LabBatchRepository)> =
        Vec::new();
    for repo in &next.repositories {
        let key = repo_key(&repo.full_name, repo.commit.as_deref());
        if let Some((_, existing)) = next_by_key.iter_mut().find(|(k, _)| k == &key) {
            *existing = repo;
        } else {
            next_by_key.push((key, repo));
        }
    }
    let repositories: Vec<LabBatchRepoChange> = base
        .repositories
        .iter()
        .map(|repo| {
            let b = tally_for(&base_tallies, &repo.project_id);
            let key = repo_key(&repo.full_name, repo.commit.as_deref());
            let n = next_by_key
                .iter()
                .find(|(k, _)| k == &key)
                .map(|(_, other)| tally_for(&next_tallies, &other.project_id))
                .unwrap_or_default();
            let br = rate_of(&b);
            let nr = rate_of(&n);
            let change = match (br, nr) {
                (None, _) | (_, None) => "unmeasured",
                (Some(br), Some(nr)) if nr < br => "regressed",
                (Some(br), Some(nr)) if nr > br => "improved",
                _ => "same",
            };
            LabBatchRepoChange {
                full_name: repo.full_name.clone(),
                commit: repo.commit.clone(),
                base: LabRepoRate {
                    graded: b.graded,
                    perfect: b.perfect,
                    perfect_rate: br,
                },
                next: LabRepoRate {
                    graded: n.graded,
                    perfect: n.perfect,
                    perfect_rate: nr,
                },
                change,
            }
        })
        .collect();
    let regressed = repositories
        .iter()
        .any(|repo| repo.change == "regressed");
    let verdict = if !reasons.is_empty() {
        "incomparable"
    } else if regressed {
        "regressed"
    } else {
        "pass"
    };
    LabBatchComparison {
        verdict,
        reasons,
        repositories,
        base: LabRepoRate {
            graded: base_summary.graded as u32,
            perfect: base_summary.perfect as u32,
            perfect_rate: base_summary.perfect_rate,
        },
        next: LabRepoRate {
            graded: next_summary.graded as u32,
            perfect: next_summary.perfect as u32,
            perfect_rate: next_summary.perfect_rate,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agentic_ad_lab_batch::{
        LAB_BATCH_MAX_REPOSITORIES, LAB_BATCH_MAX_RUNS, LabBatchRepository, LabBatchRun,
        LabRunGrade,
    };
    use crate::agentic_ad_lab::public_repository_spec;

    fn grade(tier: &str) -> LabRunGrade {
        LabRunGrade {
            tier: tier.to_string(),
            cause_key: if tier == "perfect" { "none" } else { "stuck" }.to_string(),
            cause: String::new(),
            steps_completed: None,
            steps_total: None,
            grader: "model".to_string(),
            rubric_version: "v".to_string(),
        }
    }

    fn graded_batch(tiers: &[(&str, &[&str])]) -> LabBatch {
        let entries: Vec<&LabBenchRepository> = tiers
            .iter()
            .map(|(name, _)| {
                LAB_BENCH
                    .iter()
                    .find(|entry| entry.full_name == *name)
                    .expect("bench entry")
            })
            .collect();
        let repetitions = tiers
            .iter()
            .map(|(_, list)| list.len() as u32)
            .max()
            .unwrap_or(0);
        let repositories: Vec<LabBatchRepository> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| LabBatchRepository {
                project_id: format!("p{index}"),
                full_name: entry.full_name.to_string(),
                commit: Some(entry.commit.to_string()),
            })
            .collect();
        let mut runs: Vec<LabBatchRun> = Vec::new();
        for (index, (_, list)) in tiers.iter().enumerate() {
            for (slot, tier) in list.iter().enumerate() {
                runs.push(LabBatchRun {
                    workspace_id: format!("p{index}-{slot}"),
                    project_id: format!("p{index}"),
                    slot: slot as u32,
                    run_id: format!("run-p{index}-{slot}"),
                    run_status: Some("completed".to_string()),
                    signup: "declined".to_string(),
                    grade: Some(grade(tier)),
                    probe: None,
                });
            }
        }
        LabBatch {
            id: "b".to_string(),
            name: "b".to_string(),
            ad_name: "ad".to_string(),
            procedure_sha256: "x".to_string(),
            environment: "default".to_string(),
            signup: "decline".to_string(),
            repetitions,
            repositories,
            state: "running".to_string(),
            created_at: String::new(),
            runs,
        }
    }

    #[test]
    fn bench_entries_are_pinned_and_named_after_renames() {
        assert_eq!(LAB_BENCH.len(), 25);
        assert!(LAB_BENCH.len() <= LAB_BATCH_MAX_REPOSITORIES);
        assert!(LAB_BENCH.len() * 3 <= LAB_BATCH_MAX_RUNS);
        let entry = LAB_BENCH
            .iter()
            .find(|entry| entry.full_name == "nextjs/saas-starter")
            .unwrap();
        assert_eq!(
            lab_bench_entry("leerob/next-saas-starter", Some(entry.commit)),
            Some(entry)
        );
        assert_eq!(
            lab_bench_entry("nextjs/saas-starter", Some(entry.commit)),
            Some(entry)
        );
        assert!(lab_bench_entry("leerob/next-saas-starter", Some(&"a".repeat(40))).is_none());
        for entry in LAB_BENCH {
            let spec = lab_bench_spec(entry);
            let parsed = public_repository_spec(&spec).unwrap();
            assert_eq!(parsed.full_name, entry.full_name);
            assert_eq!(parsed.commit.as_deref(), Some(entry.commit));
        }
    }

    #[test]
    fn facet_breakdown_skips_unpinned_and_rolls_up() {
        let mut batch = graded_batch(&[
            ("obro79/Continuum", &["perfect", "perfect"]),
            ("nextjs/saas-starter", &["perfect", "partial"]),
            ("satnaing/shadcn-admin", &["broken", "broken"]),
        ]);
        batch.repositories.push(LabBatchRepository {
            project_id: "x".to_string(),
            full_name: "acme/unpinned".to_string(),
            commit: None,
        });
        let rows = lab_batch_facet_breakdown(&batch);
        let framework = rows
            .iter()
            .find(|row| row.facet == "framework" && row.value == "nextjs")
            .unwrap();
        assert_eq!(framework.repositories, 2);
        assert_eq!(framework.graded, 4);
        assert_eq!(framework.perfect, 3);
        assert_eq!(framework.perfect_rate, Some(0.75));
        let react = rows
            .iter()
            .find(|row| row.facet == "framework" && row.value == "react-vite")
            .unwrap();
        assert_eq!(react.repositories, 1);
        assert_eq!(react.perfect_rate, Some(0.0));
        let supabase = rows
            .iter()
            .find(|row| row.facet == "supabase" && row.value == "client")
            .unwrap();
        assert_eq!(supabase.repositories, 1);
        assert_eq!(supabase.perfect_rate, Some(1.0));
        assert_eq!(
            rows.iter()
                .filter(|row| row.facet == "framework")
                .map(|row| row.repositories)
                .sum::<usize>(),
            3
        );
    }

    #[test]
    fn compare_batches_passes_regresses_and_marks_incomparable() {
        let before = graded_batch(&[
            ("obro79/Continuum", &["perfect"]),
            ("nextjs/saas-starter", &["partial"]),
        ]);
        let after = graded_batch(&[
            ("obro79/Continuum", &["perfect"]),
            ("nextjs/saas-starter", &["perfect"]),
        ]);
        let result = compare_lab_batches(&before, &after);
        assert_eq!(result.verdict, "pass");
        assert_eq!(
            result
                .repositories
                .iter()
                .map(|repo| repo.change)
                .collect::<Vec<_>>(),
            vec!["same", "improved"]
        );

        let base = graded_batch(&[
            ("obro79/Continuum", &["perfect", "perfect"]),
            ("nextjs/saas-starter", &["partial", "partial"]),
        ]);
        let next = graded_batch(&[
            ("obro79/Continuum", &["perfect", "broken"]),
            ("nextjs/saas-starter", &["perfect", "perfect"]),
        ]);
        let result = compare_lab_batches(&base, &next);
        assert!(result.next.perfect_rate > result.base.perfect_rate);
        assert_eq!(result.verdict, "regressed");
        assert_eq!(result.repositories[0].change, "regressed");

        let mut other = graded_batch(&[
            ("obro79/Continuum", &["perfect"]),
            ("nextjs/saas-starter", &["perfect"]),
        ]);
        other.environment = "node-nvm".to_string();
        let result = compare_lab_batches(&before, &other);
        assert_eq!(result.verdict, "incomparable");
        assert!(result
            .reasons
            .iter()
            .any(|reason| reason.contains("Different environments")));

        let mut unpinned = graded_batch(&[
            ("obro79/Continuum", &["perfect"]),
            ("nextjs/saas-starter", &["partial"]),
        ]);
        unpinned.repositories[0].commit = None;
        let result = compare_lab_batches(&unpinned, &unpinned.clone());
        assert_eq!(result.verdict, "incomparable");
        assert!(result
            .reasons
            .iter()
            .any(|reason| reason.contains("Not pinned to a commit")));
    }
}
