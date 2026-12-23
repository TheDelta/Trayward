//! What a server has to say, whichever it is: its runners with what they work on, and how many
//! pipelines (GitHub's workflow runs) wait and run in each project.

/// Why an update failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The server wants fewer requests, and none for this many seconds if it said so.
    Limited(Option<u64>),
    Other(String),
}

pub fn other(text: impl Into<String>) -> Failure {
    Failure::Other(text.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RunnerState {
    Active,
    Idle,
    Paused,
    Offline,
    /// Set up, but it never asked for a job.
    Never,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runner {
    pub name: String,
    pub state: RunnerState,
    /// The jobs it runs, as far as the login may see them.
    pub jobs: Vec<Job>,
    /// Its last contact, as the server wrote it.
    pub seen: Option<String>,
}

/// A job that runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    pub name: String,
    pub project: String,
    /// Its pipeline as it's shown: GitLab's number (`#12`), GitHub's workflow with it (`CI #12`).
    pub pipeline: Option<String>,
    /// Its branch or tag, or a merge request's (`!12`).
    pub branch: Option<String>,
    /// When it began to wait for a runner, and when one took it (unix seconds).
    pub queued: Option<i64>,
    pub started: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub path: String,
    pub pending: u64,
    pub running: u64,
}

/// Most runners one request gives.
pub const MAX_RUNNERS: usize = 100;

/// A server now. What wasn't asked for is none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub runners: Option<Vec<Runner>>,
    /// Only the user's own runners, not all of the server's.
    pub own_runners: bool,
    /// There are more runners than were asked about.
    pub more_runners: bool,
    /// No runner to see is all there's to say: the login may have no right to.
    pub hidden_runners: bool,
    pub projects: Option<Vec<Project>>,
    /// Only the projects the user is a member of.
    pub own_projects: bool,
    /// There are more projects than were asked about: this many.
    pub first_projects: Option<usize>,
    /// The server takes only few projects in one request from this login (GitLab).
    pub small_pages: bool,
    /// Few requests are left: the next update only after this many seconds (GitHub).
    pub rest: Option<u64>,
}

/// The busiest projects first.
pub fn sort(projects: &mut [Project]) {
    projects.sort_by(|a, b| (b.pending + b.running).cmp(&(a.pending + a.running)).then_with(|| a.path.cmp(&b.path)));
}

/// Those that work first, then by name.
pub fn order(a: &Runner, b: &Runner) -> std::cmp::Ordering {
    a.state.cmp(&b.state).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}
