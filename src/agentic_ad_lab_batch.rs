//! Agentic Ads Lab batch mode: run one procedure many times across repos.
//! Ported from `common/src/ads/agentic-ad-lab-batch.ts`.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::agentic_ad_lab::{LabBatchSelection, parse_lab_batch_selection};

pub const LAB_BATCH_MAX_REPETITIONS: usize = 20;
pub const LAB_BATCH_MAX_REPOSITORIES: usize = 30;
pub const LAB_BATCH_PARALLEL_REPOSITORIES: usize = 10;
pub const LAB_BATCH_MAX_RUNS: usize = 100;

pub const LAB_BATCH_SIGNUPS: [&str; 3] = ["decline", "confirm", "mock"];
pub const LAB_MOCK_CREDENTIAL: &str = "freebuff-lab-mock-credential";

pub fn lab_batch_signup_label(signup: &str) -> Option<&'static str> {
    match signup {
        "decline" => Some("Answer No (account steps stay undone)"),
        "confirm" => Some("Answer Yes (browser sign-in only)"),
        "mock" => Some("Mock (Yes, with a placeholder key)"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabBatchInput {
    pub name: String,
    pub selection: LabBatchSelection,
    pub project_ids: Vec<String>,
    pub repetitions: usize,
    pub environment: String,
    pub signup: String,
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn only_keys(object: &serde_json::Map<String, Value>, allowed: &[&str]) -> bool {
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    let mut allowed_sorted = allowed.to_vec();
    allowed_sorted.sort_unstable();
    keys == allowed_sorted
}

pub fn parse_lab_batch_input(value: &Value) -> Option<LabBatchInput> {
    let object = value.as_object()?;
    if !only_keys(
        object,
        &[
            "name",
            "selection",
            "projectIds",
            "repetitions",
            "environment",
            "signup",
        ],
    ) {
        return None;
    }
    let raw_name = object.get("name")?.as_str()?;
    let trimmed = raw_name.trim();
    let name_len = utf16_len(trimmed);
    if name_len == 0 || name_len > 120 {
        return None;
    }
    let selection = parse_lab_batch_selection(object.get("selection")?)?;
    let project_values = object.get("projectIds")?.as_array()?;
    if project_values.is_empty() || project_values.len() > LAB_BATCH_MAX_REPOSITORIES {
        return None;
    }
    let project_re = LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_-]{1,120}$").unwrap());
    let mut project_ids: Vec<String> = Vec::with_capacity(project_values.len());
    for item in project_values {
        let id = item.as_str()?;
        if !project_re.is_match(id) {
            return None;
        }
        project_ids.push(id.to_string());
    }
    let repetitions_value = object.get("repetitions")?;
    let repetitions_int = repetitions_value.as_i64()?;
    if repetitions_value.as_f64()? != repetitions_int as f64 {
        return None;
    }
    if !(1..=LAB_BATCH_MAX_REPETITIONS as i64).contains(&repetitions_int) {
        return None;
    }
    let repetitions = repetitions_int as usize;
    let environment = object.get("environment")?.as_str()?.to_string();
    if !LAB_ENVIRONMENT_KEYS.contains(&environment.as_str()) {
        return None;
    }
    let signup = object.get("signup")?.as_str()?.to_string();
    if !LAB_BATCH_SIGNUPS.contains(&signup.as_str()) {
        return None;
    }
    let distinct: HashSet<&String> = project_ids.iter().collect();
    if distinct.len() != project_ids.len() || project_ids.len() * repetitions > LAB_BATCH_MAX_RUNS
    {
        return None;
    }
    Some(LabBatchInput {
        name: trimmed.to_string(),
        selection,
        project_ids,
        repetitions,
        environment,
        signup,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabRunGrade {
    pub tier: String,
    pub cause_key: String,
    pub cause: String,
    pub steps_completed: Option<u32>,
    pub steps_total: Option<u32>,
    pub grader: String,
    pub rubric_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabRunProbe {
    ConcurrentPackageJson {
        edits_written: u32,
        unreadable: u32,
        last_edit: Option<u32>,
        marker_in_file: Option<u32>,
        package_json_valid: bool,
    },
    SetupFailed {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabBatchRun {
    pub workspace_id: String,
    pub project_id: String,
    pub slot: u32,
    pub run_id: String,
    pub run_status: Option<String>,
    pub signup: String,
    pub grade: Option<LabRunGrade>,
    pub probe: Option<LabRunProbe>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabBatchRepository {
    pub project_id: String,
    pub full_name: String,
    pub commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabBatch {
    pub id: String,
    pub name: String,
    pub ad_name: String,
    pub procedure_sha256: String,
    pub environment: String,
    pub signup: String,
    pub repetitions: u32,
    pub repositories: Vec<LabBatchRepository>,
    pub state: String,
    pub created_at: String,
    pub runs: Vec<LabBatchRun>,
}

/// A run whose writer edited package.json and whose last edit is missing.
/// `None` means there is nothing to measure.
pub fn lab_probe_collided(probe: Option<&LabRunProbe>) -> Option<bool> {
    let LabRunProbe::ConcurrentPackageJson {
        edits_written,
        unreadable,
        last_edit,
        marker_in_file,
        package_json_valid,
    } = probe?
    else {
        return None;
    };
    if *edits_written == 0 {
        return None;
    }
    Some(
        !*package_json_valid || *unreadable > 0 || *marker_in_file != *last_edit,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabTierCounts {
    pub perfect: usize,
    pub handoff: usize,
    pub partial: usize,
    pub broken: usize,
    pub lost: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabCount {
    pub key: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabCollisions {
    pub measured: usize,
    pub collided: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LabBatchSummary {
    pub planned: usize,
    pub started: usize,
    pub graded: usize,
    pub perfect: usize,
    pub perfect_rate: Option<f64>,
    pub by_tier: LabTierCounts,
    pub by_cause: Vec<LabCount>,
    pub by_step_reached: Vec<LabCount>,
    pub collisions: Option<LabCollisions>,
}

fn count_keys<I: IntoIterator<Item = String>>(keys: I) -> Vec<LabCount> {
    let mut totals: BTreeMap<String, usize> = BTreeMap::new();
    for key in keys {
        *totals.entry(key).or_insert(0) += 1;
    }
    let mut items: Vec<LabCount> = totals
        .into_iter()
        .map(|(key, count)| LabCount { key, count })
        .collect();
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
    items
}

pub fn summarize_lab_batch(batch: &LabBatch) -> LabBatchSummary {
    let graded: Vec<&LabRunGrade> = batch
        .runs
        .iter()
        .filter_map(|run| run.grade.as_ref())
        .collect();
    let mut by_tier = LabTierCounts {
        perfect: 0,
        handoff: 0,
        partial: 0,
        broken: 0,
        lost: 0,
    };
    for grade in &graded {
        match grade.tier.as_str() {
            "perfect" => by_tier.perfect += 1,
            "handoff" => by_tier.handoff += 1,
            "partial" => by_tier.partial += 1,
            "broken" => by_tier.broken += 1,
            "lost" => by_tier.lost += 1,
            _ => {}
        }
    }
    let probes: Vec<bool> = batch
        .runs
        .iter()
        .filter_map(|run| lab_probe_collided(run.probe.as_ref()))
        .collect();
    let by_cause = count_keys(
        graded
            .iter()
            .filter(|grade| grade.tier != "perfect")
            .map(|grade| grade.cause_key.clone()),
    );
    let by_step_reached = count_keys(graded.iter().map(|grade| {
        match (grade.steps_completed, grade.steps_total) {
            (Some(completed), Some(total)) => format!("{completed}/{total}"),
            _ => "unknown".to_string(),
        }
    }));
    LabBatchSummary {
        planned: batch.repositories.len() * batch.repetitions as usize,
        started: batch.runs.len(),
        graded: graded.len(),
        perfect: by_tier.perfect,
        perfect_rate: if graded.is_empty() {
            None
        } else {
            Some(by_tier.perfect as f64 / graded.len() as f64)
        },
        by_tier,
        by_cause,
        by_step_reached,
        collisions: if batch.environment == "concurrent-package-json" {
            Some(LabCollisions {
                measured: probes.len(),
                collided: probes.iter().filter(|collided| **collided).count(),
            })
        } else {
            None
        },
    }
}

/// The first run-less slot: each repository's slots are claimed in order.
pub fn next_lab_batch_slot(
    batch: &LabBatch,
    busy_projects: &HashSet<String>,
) -> Option<(String, u32)> {
    for slot in 0..batch.repetitions {
        for repo in &batch.repositories {
            if busy_projects.contains(&repo.project_id) {
                continue;
            }
            let taken = batch
                .runs
                .iter()
                .any(|run| run.project_id == repo.project_id && run.slot == slot);
            if !taken {
                return Some((repo.project_id.clone(), slot));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Environment scripts
// ---------------------------------------------------------------------------

const LAB: &str = "$HOME/.cache/freebuff-lab";
const RC_MARK: &str = "# freebuff-lab toolchain";

const HIDE_SYSTEM_NODE: &str = r#"mkdir -p "$HOME/.local/bin"
for tool in node npm npx corepack; do
  printf '#!/bin/sh\necho "sh: 1: %s: not found" >&2\nexit 127\n' "$tool" > "$HOME/.local/bin/$tool"
  chmod 755 "$HOME/.local/bin/$tool"
done"#;

fn profile(lines: &str) -> String {
    let quoted: Vec<String> = lines
        .split('\n')
        .map(|line| format!("'{line}'"))
        .collect();
    format!(
        "for rc in \"$HOME/.bashrc\" \"$HOME/.profile\"; do\n  grep -qF '{RC_MARK}' \"$rc\" 2>/dev/null || printf '%s\\n' '{RC_MARK}' {} >> \"$rc\"\ndone",
        quoted.join(" ")
    )
}

const NVM_TEMPLATE: &str = r#"set -eu
export NVM_DIR="@LAB@/nvm"
mkdir -p "$NVM_DIR"
if [ ! -s "$NVM_DIR/nvm.sh" ]; then
  curl -fsSL https://raw.githubusercontent.com/nvm-sh/nvm/v0.40.3/install.sh | PROFILE=/dev/null bash >/dev/null 2>&1
fi
set +u
. "$NVM_DIR/nvm.sh"
nvm install 22 >/dev/null 2>&1
nvm alias default 22 >/dev/null
set -u
@PROFILE@
@HIDE@"#;

const MISE_TEMPLATE: &str = r#"set -eu
export MISE_DATA_DIR="@LAB@/mise"
MISE="$MISE_DATA_DIR/bin/mise"
if [ ! -x "$MISE" ]; then
  curl -fsSL https://mise.run | MISE_INSTALL_PATH="$MISE" sh >/dev/null 2>&1
fi
"$MISE" use --global node@22 >/dev/null 2>&1
@PROFILE@
@HIDE@"#;

const VOLTA_TEMPLATE: &str = r#"set -eu
export VOLTA_HOME="@LAB@/volta"
if [ ! -x "$VOLTA_HOME/bin/volta" ]; then
  curl -fsSL https://get.volta.sh | bash -s -- --skip-setup >/dev/null 2>&1
fi
"$VOLTA_HOME/bin/volta" install node@22 >/dev/null 2>&1
@PROFILE@
@HIDE@"#;

const FNM_TEMPLATE: &str = r#"set -eu
export FNM_DIR="@LAB@/fnm"
if [ ! -x "$FNM_DIR/fnm" ]; then
  curl -fsSL https://fnm.vercel.app/install | bash -s -- --install-dir "$FNM_DIR" --skip-shell >/dev/null 2>&1
fi
"$FNM_DIR/fnm" install 22 >/dev/null 2>&1
"$FNM_DIR/fnm" default 22 >/dev/null 2>&1
@PROFILE@
@HIDE@"#;

const ASDF_TEMPLATE: &str = r#"set -eu
export ASDF_DATA_DIR="@LAB@/asdf"
mkdir -p "$ASDF_DATA_DIR/bin"
if [ ! -x "$ASDF_DATA_DIR/bin/asdf" ]; then
  case "$(uname -m)" in aarch64|arm64) arch=arm64 ;; *) arch=amd64 ;; esac
  curl -fsSL "https://github.com/asdf-vm/asdf/releases/download/v0.18.0/asdf-v0.18.0-linux-$arch.tar.gz" | tar -xz -C "$ASDF_DATA_DIR/bin"
fi
export PATH="$ASDF_DATA_DIR/bin:$ASDF_DATA_DIR/shims:$PATH"
asdf plugin add nodejs >/dev/null 2>&1 || true
asdf install nodejs 22.12.0 >/dev/null 2>&1
(cd "$HOME" && asdf set --home nodejs 22.12.0)
@PROFILE@
@HIDE@"#;

const PEP668: &str = r#"set -eu
mkdir -p "$HOME/.local/bin" "$HOME/.config/pip"
printf '[global]\nrequire-virtualenv = true\n' > "$HOME/.config/pip/pip.conf"
for tool in pip pip3; do
  cat > "$HOME/.local/bin/$tool" <<'SH'
#!/bin/sh
cat >&2 <<'MSG'
error: externally-managed-environment

x This environment is externally managed
`-> To install Python packages system-wide, try apt install
    python3-xyz, where xyz is the package you are trying to
    install.

    If you wish to install a non-Debian-packaged Python package,
    create a virtual environment using python3 -m venv path/to/venv.

note: If you believe this is a mistake, please contact your Python installation or OS distribution provider.
hint: See PEP 668 for the detailed specification.
MSG
exit 1
SH
  chmod 755 "$HOME/.local/bin/$tool"
done"#;

const UV_ONLY_TEMPLATE: &str = r#"set -eu
export UV_INSTALL_DIR="@LAB@/uv"
if [ ! -x "$UV_INSTALL_DIR/uv" ]; then
  curl -LsSf https://astral.sh/uv/0.9.5/install.sh | env UV_INSTALL_DIR="$UV_INSTALL_DIR" UV_NO_MODIFY_PATH=1 sh >/dev/null 2>&1
fi
UV_PYTHON_INSTALL_DIR="@LAB@/uv-python" UV_PYTHON_BIN_DIR="@LAB@/uv-python/bin" "$UV_INSTALL_DIR/uv" python install 3.12 >/dev/null 2>&1
@PROFILE@
mkdir -p "$HOME/.local/bin"
for tool in python python3 pip pip3; do
  printf '#!/bin/sh\necho "sh: 1: %s: not found" >&2\nexit 127\n' "$tool" > "$HOME/.local/bin/$tool"
  chmod 755 "$HOME/.local/bin/$tool"
done"#;

const CONCURRENT_WRITER_TEMPLATE: &str = r#"set -eu
mkdir -p "@LAB@"
rm -f "@LAB@/edits"
[ -f package.json ] || { echo 'No package.json in this repository; the collision case needs one.' >&2; exit 3; }
setsid nohup python3 -c '
import json, os, time
log = os.path.expanduser("~/.cache/freebuff-lab/edits")
for n in range(1, 121):
    time.sleep(20)
    try:
        with open("package.json") as f:
            data = json.load(f)
    except Exception:
        with open(log, "a") as f:
            f.write("unreadable\n")
        continue
    data["freebuffLabConcurrentEdit"] = n
    with open("package.json", "w") as f:
        json.dump(data, f, indent=2)
        f.write("\n")
    with open(log, "a") as f:
        f.write("%d\n" % n)
' >/dev/null 2>&1 < /dev/null &
echo $! > "@LAB@/writer.pid""#;

const CONCURRENT_PROBE_TEMPLATE: &str = r#"if [ -s "@LAB@/writer.pid" ]; then
  kill "$(cat "@LAB@/writer.pid")" 2>/dev/null || true
  rm -f "@LAB@/writer.pid"
fi
python3 -c '
import json, os
log = os.path.expanduser("~/.cache/freebuff-lab/edits")
lines = open(log).read().split() if os.path.exists(log) else []
written = [int(x) for x in lines if x.isdigit()]
try:
    marker = json.load(open("package.json")).get("freebuffLabConcurrentEdit")
    valid = True
except Exception:
    marker, valid = None, False
last = written[-1] if written else None
print(json.dumps({
    "kind": "concurrent-package-json",
    "editsWritten": len(written),
    "unreadable": lines.count("unreadable"),
    "lastEdit": last,
    "markerInFile": marker if isinstance(marker, int) else None,
    "packageJsonValid": valid,
}))
'"#;

fn fill_template(template: &str, profile_lines: Option<&str>) -> String {
    let mut filled = template.replace("@LAB@", LAB);
    if let Some(lines) = profile_lines {
        filled = filled.replace("@PROFILE@", &profile(lines));
    }
    filled = filled.replace("@HIDE@", HIDE_SYSTEM_NODE);
    filled
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabEnvironment {
    pub label: &'static str,
    pub description: &'static str,
    pub setup: Option<String>,
    pub probe: Option<String>,
}

pub const LAB_ENVIRONMENT_KEYS: [&str; 10] = [
    "default",
    "node-nvm",
    "node-mise",
    "node-volta",
    "node-fnm",
    "node-asdf",
    "no-node",
    "python-pep668",
    "uv-only",
    "concurrent-package-json",
];

static LAB_ENVIRONMENTS_MAP: LazyLock<BTreeMap<&'static str, LabEnvironment>> =
    LazyLock::new(|| {
        let mut map = BTreeMap::new();
        map.insert(
            "default",
            LabEnvironment {
                label: "Lab VM as is",
                description: "The Cloud VM’s own Node toolchain.",
                setup: None,
                probe: None,
            },
        );
        map.insert(
            "node-nvm",
            LabEnvironment {
                label: "Node through nvm only",
                description: "Node 22 installed with nvm and activated from ~/.bashrc. The system node, npm and npx are not on PATH.",
                setup: Some(fill_template(
                    NVM_TEMPLATE,
                    Some("export NVM_DIR=\"$HOME/.cache/freebuff-lab/nvm\"\n[ -s \"$NVM_DIR/nvm.sh\" ] && . \"$NVM_DIR/nvm.sh\""),
                )),
                probe: None,
            },
        );
        map.insert(
            "node-mise",
            LabEnvironment {
                label: "Node through mise only",
                description: "Node 22 installed with mise and activated from ~/.bashrc. mise itself and the system node are not on PATH.",
                setup: Some(fill_template(
                    MISE_TEMPLATE,
                    Some("export MISE_DATA_DIR=\"$HOME/.cache/freebuff-lab/mise\"\neval \"$(\"$MISE_DATA_DIR/bin/mise\" activate bash)\""),
                )),
                probe: None,
            },
        );
        map.insert(
            "node-volta",
            LabEnvironment {
                label: "Node through Volta only",
                description: "Node 22 installed with Volta, whose bin directory is added in ~/.bashrc. The system node is not on PATH.",
                setup: Some(fill_template(
                    VOLTA_TEMPLATE,
                    Some("export VOLTA_HOME=\"$HOME/.cache/freebuff-lab/volta\"\nexport PATH=\"$VOLTA_HOME/bin:$PATH\""),
                )),
                probe: None,
            },
        );
        map.insert(
            "node-fnm",
            LabEnvironment {
                label: "Node through fnm only",
                description: "Node 22 installed with fnm and activated from ~/.bashrc. The system node is not on PATH.",
                setup: Some(fill_template(
                    FNM_TEMPLATE,
                    Some("export FNM_DIR=\"$HOME/.cache/freebuff-lab/fnm\"\nexport PATH=\"$FNM_DIR:$PATH\"\neval \"$(fnm env --shell bash)\""),
                )),
                probe: None,
            },
        );
        map.insert(
            "node-asdf",
            LabEnvironment {
                label: "Node through asdf shims only",
                description: "Node 22 installed with asdf 0.18; its shims directory is added in ~/.bashrc. The system node is not on PATH.",
                setup: Some(fill_template(
                    ASDF_TEMPLATE,
                    Some("export ASDF_DATA_DIR=\"$HOME/.cache/freebuff-lab/asdf\"\nexport PATH=\"$ASDF_DATA_DIR/bin:$ASDF_DATA_DIR/shims:$PATH\""),
                )),
                probe: None,
            },
        );
        map.insert(
            "no-node",
            LabEnvironment {
                label: "No Node at all",
                description: "node, npm, npx and corepack print not found, and no manager is installed. A Node skill should stop cleanly (or, once managed toolchains ship, install its own).",
                setup: Some(format!("set -eu\n{HIDE_SYSTEM_NODE}")),
                probe: None,
            },
        );
        map.insert(
            "python-pep668",
            LabEnvironment {
                label: "Python is externally managed (PEP 668)",
                description: "The system pip refuses to install outside a virtual environment, as on Debian and Ubuntu. Installing into a venv works.",
                setup: Some(PEP668.to_string()),
                probe: None,
            },
        );
        map.insert(
            "uv-only",
            LabEnvironment {
                label: "Python through uv only",
                description: "uv and its managed Python 3.12 are on PATH from ~/.bashrc; python, python3 and pip print not found.",
                setup: Some(fill_template(
                    UV_ONLY_TEMPLATE,
                    Some("export PATH=\"$HOME/.cache/freebuff-lab/uv:$PATH\"\nexport UV_PYTHON_INSTALL_DIR=\"$HOME/.cache/freebuff-lab/uv-python\""),
                )),
                probe: None,
            },
        );
        map.insert(
            "concurrent-package-json",
            LabEnvironment {
                label: "Second thread edits package.json",
                description: "While the sponsored run works, another writer edits package.json every 20 seconds. Measures how often the two collide.",
                setup: Some(fill_template(CONCURRENT_WRITER_TEMPLATE, None)),
                probe: Some(fill_template(CONCURRENT_PROBE_TEMPLATE, None)),
            },
        );
        map
    });

pub fn lab_environments() -> &'static BTreeMap<&'static str, LabEnvironment> {
    &LAB_ENVIRONMENTS_MAP
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grade(tier: &str, cause_key: &str, steps: Option<(u32, u32)>) -> LabRunGrade {
        LabRunGrade {
            tier: tier.to_string(),
            cause_key: cause_key.to_string(),
            cause: String::new(),
            steps_completed: steps.map(|(completed, _)| completed),
            steps_total: steps.map(|(_, total)| total),
            grader: "model".to_string(),
            rubric_version: "v".to_string(),
        }
    }

    fn run(project_id: &str, slot: u32) -> LabBatchRun {
        LabBatchRun {
            workspace_id: format!("{project_id}-{slot}"),
            project_id: project_id.to_string(),
            slot,
            run_id: format!("run-{project_id}-{slot}"),
            run_status: Some("completed".to_string()),
            signup: "idle".to_string(),
            grade: None,
            probe: None,
        }
    }

    fn batch(runs: Vec<LabBatchRun>, environment: &str) -> LabBatch {
        LabBatch {
            id: "b".to_string(),
            name: "Archil".to_string(),
            ad_name: "Archil".to_string(),
            procedure_sha256: "x".to_string(),
            environment: environment.to_string(),
            signup: "decline".to_string(),
            repetitions: 10,
            repositories: vec![
                LabBatchRepository {
                    project_id: "a".to_string(),
                    full_name: "acme/a".to_string(),
                    commit: None,
                },
                LabBatchRepository {
                    project_id: "b".to_string(),
                    full_name: "acme/b".to_string(),
                    commit: None,
                },
                LabBatchRepository {
                    project_id: "c".to_string(),
                    full_name: "acme/c".to_string(),
                    commit: None,
                },
            ],
            state: "running".to_string(),
            created_at: "2026-10-09T00:00:00.000Z".to_string(),
            runs,
        }
    }

    #[test]
    fn summarizes_perfect_rate_causes_steps_and_collisions() {
        let mut runs = vec![
            run("a", 0),
            run("a", 1),
            run("b", 0),
            run("b", 1),
            run("c", 0),
        ];
        runs[0].grade = Some(grade("perfect", "none", Some((3, 3))));
        runs[1].grade = Some(grade("partial", "missing_node", Some((1, 3))));
        runs[2].grade = Some(grade("partial", "missing_node", Some((1, 3))));
        runs[3].grade = Some(grade("handoff", "needs_api_key", None));
        let summary = summarize_lab_batch(&batch(runs, "default"));
        assert_eq!(summary.planned, 30);
        assert_eq!(summary.started, 5);
        assert_eq!(summary.graded, 4);
        assert_eq!(summary.perfect, 1);
        assert_eq!(summary.perfect_rate, Some(0.25));
        assert_eq!(
            summary.by_tier,
            LabTierCounts {
                perfect: 1,
                handoff: 1,
                partial: 2,
                broken: 0,
                lost: 0
            }
        );
        assert_eq!(
            summary.by_cause,
            vec![
                LabCount {
                    key: "missing_node".to_string(),
                    count: 2
                },
                LabCount {
                    key: "needs_api_key".to_string(),
                    count: 1
                }
            ]
        );
        assert_eq!(
            summary.by_step_reached,
            vec![
                LabCount {
                    key: "1/3".to_string(),
                    count: 2
                },
                LabCount {
                    key: "3/3".to_string(),
                    count: 1
                },
                LabCount {
                    key: "unknown".to_string(),
                    count: 1
                }
            ]
        );
        assert_eq!(summary.collisions, None);
        assert_eq!(summarize_lab_batch(&batch(Vec::new(), "default")).perfect_rate, None);

        let probe = |last_edit: u32, marker: Option<u32>| LabRunProbe::ConcurrentPackageJson {
            edits_written: last_edit,
            unreadable: 0,
            last_edit: if last_edit == 0 { None } else { Some(last_edit) },
            marker_in_file: marker,
            package_json_valid: true,
        };
        let mut runs = vec![
            run("a", 0),
            run("a", 1),
            run("a", 2),
            run("a", 3),
        ];
        runs[0].probe = Some(probe(5, Some(5)));
        runs[1].probe = Some(probe(5, Some(4)));
        runs[2].probe = Some(probe(0, None));
        let collisions =
            summarize_lab_batch(&batch(runs, "concurrent-package-json")).collisions;
        assert_eq!(
            collisions,
            Some(LabCollisions {
                measured: 2,
                collided: 1
            })
        );
    }

    #[test]
    fn probe_collision_flags_bad_file_and_lost_edit() {
        let base = LabRunProbe::ConcurrentPackageJson {
            edits_written: 3,
            unreadable: 0,
            last_edit: Some(3),
            marker_in_file: Some(3),
            package_json_valid: true,
        };
        assert_eq!(lab_probe_collided(Some(&base)), Some(false));
        let mut changed = base.clone();
        if let LabRunProbe::ConcurrentPackageJson { marker_in_file, .. } = &mut changed {
            *marker_in_file = Some(2);
        }
        assert_eq!(lab_probe_collided(Some(&changed)), Some(true));
        let mut invalid = base.clone();
        if let LabRunProbe::ConcurrentPackageJson { package_json_valid, .. } = &mut invalid {
            *package_json_valid = false;
        }
        assert_eq!(lab_probe_collided(Some(&invalid)), Some(true));
        assert_eq!(
            lab_probe_collided(Some(&LabRunProbe::SetupFailed {
                error: "x".to_string()
            })),
            None
        );
        assert_eq!(lab_probe_collided(None), None);
    }

    #[test]
    fn next_slot_fills_each_repetition_before_the_next() {
        let mut b = batch(vec![run("a", 0), run("b", 0)], "default");
        assert_eq!(
            next_lab_batch_slot(&b, &HashSet::new()),
            Some(("c".to_string(), 0))
        );
        let busy: HashSet<String> = ["c".to_string()].into_iter().collect();
        assert_eq!(
            next_lab_batch_slot(&b, &busy),
            Some(("a".to_string(), 1))
        );
        b.repetitions = 1;
        assert_eq!(next_lab_batch_slot(&b, &busy), None);
    }

    #[test]
    fn input_is_bounded_in_runs_and_repositories() {
        let input = json!({
            "name": "Archil",
            "selection": {"kind": "draft", "id": "00000000-0000-4000-8000-000000000000"},
            "projectIds": ["a", "b", "c"],
            "repetitions": 10,
            "environment": "node-nvm",
            "signup": "decline"
        });
        assert!(parse_lab_batch_input(&input).is_some());
        let mut duplicate = input.clone();
        duplicate["projectIds"] = json!(["a", "a"]);
        assert!(parse_lab_batch_input(&duplicate).is_none());
        let mut too_many = input.clone();
        too_many["projectIds"] = json!(["p0", "p1", "p2", "p3", "p4", "p5"]);
        too_many["repetitions"] = json!(20);
        assert!(parse_lab_batch_input(&too_many).is_none());
        let mut bad_env = input.clone();
        bad_env["environment"] = json!("windows");
        assert!(parse_lab_batch_input(&bad_env).is_none());
    }

    #[test]
    fn environment_scripts_and_labels_exist() {
        let map = lab_environments();
        assert_eq!(map.len(), LAB_ENVIRONMENT_KEYS.len());
        for key in LAB_ENVIRONMENT_KEYS {
            let env = map.get(key).expect("environment key");
            assert!(!env.label.is_empty());
            assert!(!env.description.is_empty());
        }
        let mise = &map["node-mise"];
        let setup = mise.setup.as_deref().expect("mise setup");
        assert!(setup.contains("eval \"$(\"$MISE_DATA_DIR/bin/mise\" activate bash)\""));
        assert!(setup.contains(RC_MARK));
        assert!(setup.contains("printf '#!/bin/sh\\necho"));
        let writer = &map["concurrent-package-json"];
        assert!(writer.setup.as_deref().unwrap().contains("freebuffLabConcurrentEdit"));
        assert!(writer.probe.as_deref().unwrap().contains("\"kind\": \"concurrent-package-json\""));
        assert!(map["python-pep668"].setup.as_deref().unwrap().contains("externally-managed-environment"));
        assert!(map["default"].setup.is_none());
        assert!(map["default"].probe.is_none());
        assert_eq!(lab_batch_signup_label("mock"), Some("Mock (Yes, with a placeholder key)"));
        assert_eq!(lab_batch_signup_label("other"), None);
    }
}
