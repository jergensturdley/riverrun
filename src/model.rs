// Data model, stored as JSON (see docs/mechanics.md).

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    let n = N.fetch_add(1, Ordering::Relaxed);
    format!("r{:x}-{}", now_secs(), n)
}

// ---------- condition kinds ----------

pub const KINDS: [&str; 15] = [
    "name",
    "extension",
    "kind",
    "size_bytes",
    "tags",
    "color_label",
    "contents",
    "created_at",
    "date_modified",
    "date_added",
    "downloaded_from",
    "downloaded_with",
    "where_from",
    // rebuild extras (superset of the original 13)
    "path",
    "parent",
];

/// Operators the original allows per kind; ours widens some on purpose.
pub fn allowed_operators(kind: &str) -> &'static [&'static str] {
    match kind {
        "kind" | "color_label" => &["is", "is_not"],
        "size_bytes" => &["is", "is_not", "greater_than", "less_than"],
        "created_at" | "date_modified" | "date_added" => {
            &["before", "after", "older_than", "within_last"]
        }
        // name/extension/tags/contents/downloaded_from/downloaded_with/where_from/path/parent:
        // string operators; original restricted dates/sizes only. We allow the string set here.
        _ => &[
            "is",
            "is_not",
            "contains",
            "does_not_contain",
            "starts_with",
            "not_starts_with",
            "ends_with",
            "not_ends_with",
            "matches_regex",
        ],
    }
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "name" => "Name",
        "extension" => "Extension",
        "kind" => "Kind",
        "size_bytes" => "Size",
        "tags" => "Tags",
        "color_label" => "Color label",
        "contents" => "Contents",
        "created_at" => "Date created",
        "date_modified" => "Date modified",
        "date_added" => "Date added",
        "downloaded_from" => "Downloaded from",
        "downloaded_with" => "Downloaded with",
        "where_from" => "Where from (raw)",
        "path" => "Path",
        "parent" => "Parent folder",
        _ => "?",
    }
}

pub fn operator_label(op: &str) -> &'static str {
    match op {
        "is" => "is",
        "is_not" => "is not",
        "contains" => "contains",
        "does_not_contain" => "does not contain",
        "starts_with" => "starts with",
        "ends_with" => "ends with",
        "not_starts_with" => "does not start with",
        "not_ends_with" => "does not end with",
        "matches_regex" => "matches regex",
        "greater_than" => "greater than",
        "less_than" => "less than",
        "before" => "before",
        "after" => "after",
        "older_than" => "older than",
        "within_last" => "within the last",
        _ => "?",
    }
}

/// Placeholder text for the condition value field, per kind + operator.
pub fn value_hint(kind: &str, op: &str) -> &'static str {
    match (kind, op) {
        ("size_bytes", _) => "e.g. 100 MB",
        ("created_at" | "date_modified" | "date_added", "older_than" | "within_last") => "e.g. 30 days",
        ("created_at" | "date_modified" | "date_added", _) => "yyyy-MM-dd",
        ("color_label", _) => "blue, red, ...",
        ("kind", _) => "image, video, archive, ...",
        ("downloaded_from" | "where_from", _) => "example.com or https://example.com/file",
        ("downloaded_with", _) => "Safari, Chrome, ...",
        ("extension", _) => "pdf, zip, ... (comma list ok)",
        ("tags", _) => "receipt, tax (comma list ok)",
        ("contents", "matches_regex") => "regex over the file's text",
        _ => "value (comma list matches any)",
    }
}

pub const COLOR_LABELS: [&str; 8] = [
    "blue",
    "purple",
    "pink",
    "red",
    "orange",
    "yellow",
    "green",
    "graphite",
];

/// Category names returned by kind detection.
pub const FILE_KINDS: [&str; 9] = [
    "image",
    "video",
    "audio",
    "document",
    "archive",
    "presentation",
    "spreadsheet",
    "pdf",
    "other",
];

// ---------- actions ----------

pub const ACTIONS: [&str; 15] = [
    "move_to_folder",
    "copy_to_folder",
    "move_to_trash",
    "delete",
    "rename",
    "add_tag",
    "remove_tag",
    "set_color_label",
    "run_script",
    "run_shortcut",
    "compress",
    "uncompress",
    "import_to_library",
    "open_application",
    "pass_file_to_application",
];

pub fn action_label(kind: &str) -> &'static str {
    match kind {
        "move_to_folder" => "Move to folder",
        "copy_to_folder" => "Copy to folder",
        "move_to_trash" => "Move to Trash",
        "delete" => "Delete permanently",
        "rename" => "Rename",
        "add_tag" => "Add tag",
        "remove_tag" => "Remove tag",
        "set_color_label" => "Set color label",
        "run_script" => "Run bash script",
        "run_shortcut" => "Run shortcut",
        "compress" => "Compress (ZIP)",
        "uncompress" => "Uncompress (ZIP)",
        "import_to_library" => "Import to library",
        "open_application" => "Open application",
        "pass_file_to_application" => "Pass file to application",
        _ => "?",
    }
}

/// Which params an action needs; drives both the editor and the executor.
#[derive(Clone, Copy, PartialEq)]
pub enum Param {
    Destination,   // folder path, supports {year} {month} {day}
    ArchiveName,   // {name} {timestamp}
    RenamePattern, // {name} {extension} {current_date}
    Tags,          // comma separated
    ColorLabel,    // one of COLOR_LABELS or "clear"
    CleanFileName, // bool: kebab-case slug the result
    Script,        // bash body, $RIVERRUN_FILE
    ShortcutName,
    LibraryType,   // photos | music | tv (default music)
    Playlist,      // optional target_playlist
    ApplicationPath,
    PassFile, // bool: open with matched file
    Conflict, // skip | replace
    DeleteSource, // bool, compress extra
}

pub fn action_params(kind: &str) -> &'static [Param] {
    match kind {
        "move_to_folder" | "copy_to_folder" => &[Param::Destination, Param::Conflict],
        "move_to_trash" | "delete" => &[],
        "rename" => &[Param::RenamePattern, Param::CleanFileName],
        "add_tag" | "remove_tag" => &[Param::Tags],
        "set_color_label" => &[Param::ColorLabel],
        "run_script" => &[Param::Script],
        "run_shortcut" => &[Param::ShortcutName, Param::PassFile],
        "compress" => &[Param::Destination, Param::ArchiveName, Param::DeleteSource],
        "uncompress" => &[],
        "import_to_library" => &[Param::LibraryType, Param::Playlist],
        "open_application" => &[Param::ApplicationPath, Param::PassFile],
        "pass_file_to_application" => &[Param::ApplicationPath],
        _ => &[],
    }
}

// ---------- structs ----------

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Condition {
    pub id: String,
    pub kind: String,
    pub operator: String,
    pub value: String,
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Action {
    pub id: String,
    pub kind: String,
    pub params: std::collections::BTreeMap<String, String>,
    pub position: usize,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Rule {
    pub id: String,
    pub folder_id: String,
    pub name: String,
    pub enabled: bool,
    /// Every mandatory condition must match (each value may be a list: any listed value matches).
    pub mandatory: Vec<Condition>,
    /// If any optional conditions exist, at least one of them must also match.
    pub optional: Vec<Condition>,
    pub recursion_depth: u32, // 0 = source folder only; u32::MAX = all levels
    pub auto_run: bool, // rebuild extra: false = only Run Now (original pauses per folder)
    pub priority: u64,
    pub created_at: u64,
    pub actions: Vec<Action>,
}

impl Default for Rule {
    fn default() -> Self {
        Rule::new("", 0)
    }
}

impl Rule {
    pub fn new(folder_id: &str, priority: u64) -> Self {
        Rule {
            id: new_id(),
            folder_id: folder_id.to_string(),
            name: "New rule".into(),
            enabled: true,
            mandatory: vec![],
            optional: vec![],
            recursion_depth: 0,
            auto_run: true,
            priority,
            created_at: now_secs(),
            actions: vec![],
        }
    }

    pub fn all_conditions(&self) -> impl Iterator<Item = &Condition> {
        self.mandatory.iter().chain(self.optional.iter())
    }

    /// Files can start matching just because time passed, with no file event to notice it.
    pub fn matches_by_age(&self) -> bool {
        self.all_conditions().any(|c| c.operator == "older_than")
    }

    pub fn scope_label(&self) -> String {
        if self.recursion_depth == u32::MAX {
            "All subfolder levels".into()
        } else if self.recursion_depth == 0 {
            "Source folder".into()
        } else {
            format!("{} subfolder level(s)", self.recursion_depth)
        }
    }

    pub fn max_depth(&self) -> u32 {
        if self.recursion_depth == u32::MAX {
            u32::MAX
        } else {
            self.recursion_depth
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Folder {
    pub id: String,
    pub path: String,
    pub enabled: bool,
    pub priority: u64,
    pub created_at: u64,
}

impl Folder {
    pub fn name(&self) -> String {
        crate::engine::file_name(&crate::engine::shellexpand(&self.path))
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct HistoryEntry {
    pub id: String,
    pub batch_id: String,
    pub rule_id: Option<String>,
    pub rule_name: String,
    pub action_kind: String,
    pub original_path: String,
    pub result_path: String,
    pub undo: Option<UndoInfo>,
    pub reversible: bool,
    pub status: String, // applied | undone | failed | skipped | needs_confirmation
    pub message: Option<String>,
    pub created_at: u64,
}

impl HistoryEntry {
    /// A failed rule can still have moved the file first.
    pub fn can_undo(&self) -> bool {
        self.reversible && matches!(self.status.as_str(), "applied" | "failed")
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct UndoInfo {
    pub move_from: Option<String>, // move result back here
    pub move_to: Option<String>,   // …from here
    pub copy_created: Option<String>, // written by builds before `created`
    pub created: Vec<String>,         // every copy, archive or extracted folder
    pub renamed_from: Option<String>,
    pub tags_before: Option<String>, // comma separated
    pub restored_path: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CustomTag {
    pub name: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(default)]
pub struct Settings {
    pub watching_paused: bool,
    /// when a pause ends by itself (epoch seconds); 0 = not before the user says so
    pub paused_until: u64,
    pub settle_interval_secs: f64, // original: 1.0 (hardcoded)
    pub history_max_days: u64,     // original setting history_max_days
    pub notifications: bool,
    pub preview_limit: usize, // original matchLimit, estimated 200
    pub launch_at_login: bool,
    pub show_dock_icon: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            watching_paused: false,
            paused_until: 0,
            settle_interval_secs: 1.0,
            history_max_days: 30,
            notifications: false,
            preview_limit: 200,
            launch_at_login: false,
            show_dock_icon: true,
        }
    }
}

impl Settings {
    pub fn pause(&mut self, until: u64) {
        (self.watching_paused, self.paused_until) = (true, until);
    }

    pub fn resume(&mut self) {
        (self.watching_paused, self.paused_until) = (false, 0);
    }
}

#[derive(Serialize, Deserialize, Debug, Default, Clone)]
#[serde(default)]
pub struct Store {
    pub folders: Vec<Folder>,
    pub rules: Vec<Rule>,
    pub history: Vec<HistoryEntry>,
    pub custom_tags: Vec<CustomTag>,
    pub settings: Settings,
}

const HISTORY_MAX: usize = 5000;

impl Store {
    pub fn rules_for(&self, folder_id: &str) -> Vec<&Rule> {
        let mut rs: Vec<&Rule> = self
            .rules
            .iter()
            .filter(|r| r.folder_id == folder_id)
            .collect();
        rs.sort_by_key(|r| (r.priority, r.created_at));
        rs
    }

    pub fn folders_sorted(&self) -> Vec<&Folder> {
        let mut fs: Vec<&Folder> = self.folders.iter().collect();
        fs.sort_by_key(|f| (f.priority, f.created_at));
        fs
    }

    pub fn next_rule_priority(&self, folder_id: &str) -> u64 {
        self.rules
            .iter()
            .filter(|r| r.folder_id == folder_id)
            .map(|r| r.priority)
            .max()
            .map(|p| p + 1)
            .unwrap_or(0)
    }

    pub fn prune_history(&mut self, now: u64) {
        let cutoff = now.saturating_sub(self.settings.history_max_days.saturating_mul(86400));
        self.history.retain(|h| h.created_at >= cutoff);
        // the whole store is rewritten on every save: keep a runaway rule from bloating it
        let excess = self.history.len().saturating_sub(HISTORY_MAX);
        self.history.drain(..excess);
    }
}

// Demo store used for the screenshot pass so the window shows a populated UI
// without touching real user data.
pub fn demo_store() -> Store {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/me".into());
    let f1 = Folder {
        id: "f-downloads".into(),
        path: format!("{}/Downloads", home),
        enabled: true,
        priority: 0,
        created_at: 1,
    };
    let f2 = Folder {
        id: "f-references".into(),
        path: "/Volumes/Media/references".into(),
        enabled: true,
        priority: 1,
        created_at: 2,
    };
    let mut r1 = Rule::new(&f1.id, 0);
    r1.name = "Camera photos".to_string();
    r1.mandatory = vec![Condition {
        id: new_id(),
        kind: "name".into(),
        operator: "contains".into(),
        value: "IMG_".into(),
    }];
    r1.actions = vec![
        Action {
            id: new_id(),
            kind: "move_to_folder".into(),
            params: [
                ("destination".to_string(), "/Volumes/Media/photos".to_string()),
                ("conflict".to_string(), "rename".to_string()),
            ]
            .into_iter()
            .collect(),
            position: 0,
        },
        Action {
            id: new_id(),
            kind: "rename".into(),
            params: [(
                "pattern".to_string(),
                "IMG_{date_created}".to_string(),
            )]
            .into_iter()
            .collect(),
            position: 1,
        },
    ];
    let mut r2 = Rule::new(&f1.id, 1);
    r2.name = "3D prints".to_string();
    r2.optional = vec![
        Condition {
            id: new_id(),
            kind: "extension".into(),
            operator: "is".into(),
            value: ".stl".into(),
        },
        Condition {
            id: new_id(),
            kind: "extension".into(),
            operator: "is".into(),
            value: ".3mf".into(),
        },
        Condition {
            id: new_id(),
            kind: "extension".into(),
            operator: "is".into(),
            value: ".step".into(),
        },
    ];
    r2.actions = vec![Action {
        id: new_id(),
        kind: "move_to_folder".into(),
        params: [
            ("destination".to_string(), "/Volumes/Archive/3D prints".to_string()),
            ("conflict".to_string(), "rename".to_string()),
        ]
        .into_iter()
        .collect(),
        position: 0,
    }];
    let mut r4 = Rule::new(&f1.id, 2);
    r4.name = "Screenshots".to_string();
    r4.mandatory = vec![Condition {
        id: new_id(),
        kind: "name".into(),
        operator: "contains".into(),
        value: "Screenshot".into(),
    }];
    r4.actions = vec![Action {
        id: new_id(),
        kind: "move_to_folder".into(),
        params: [
            ("destination".to_string(), "/Volumes/Media/photos".to_string()),
            ("conflict".to_string(), "rename".to_string()),
        ]
        .into_iter()
        .collect(),
        position: 0,
    }];
    let mut r5 = Rule::new(&f2.id, 1);
    r5.name = "Installer DMGs".to_string();
    r5.mandatory = vec![Condition {
        id: new_id(),
        kind: "extension".into(),
        operator: "is".into(),
        value: "dmg".into(),
    }];
    r5.actions = vec![Action {
        id: new_id(),
        kind: "move_to_trash".into(),
        params: [].into_iter().collect(),
        position: 0,
    }];
    let mut r6 = Rule::new(&f2.id, 2);
    r6.name = "Invoices to Tags".to_string();
    r6.mandatory = vec![Condition {
        id: new_id(),
        kind: "name".into(),
        operator: "contains".into(),
        value: "invoice".into(),
    }];
    r6.optional = vec![Condition {
        id: new_id(),
        kind: "extension".into(),
        operator: "is".into(),
        value: "pdf".into(),
    }];
    r6.actions = vec![Action {
        id: new_id(),
        kind: "add_tag".into(),
        params: [("tags".to_string(), "receipt".to_string())]
            .into_iter()
            .collect(),
        position: 0,
    }];
    let mut r3 = Rule::new(&f2.id, 0);
    r3.name = "Old PDFs to Trash".to_string();
    r3.recursion_depth = 2;
    r3.mandatory = vec![
        Condition {
            id: new_id(),
            kind: "extension".into(),
            operator: "is".into(),
            value: "pdf".into(),
        },
        Condition {
            id: new_id(),
            kind: "date_modified".into(),
            operator: "older_than".into(),
            value: "30 days".into(),
        },
    ];
    r3.actions = vec![Action {
        id: new_id(),
        kind: "move_to_trash".into(),
        params: [].into_iter().collect(),
        position: 0,
    }];
    // seed activity so the usage meter and run stats show real-looking numbers
    let mut history = Vec::new();
    let seed = [
        (&r1, 125usize),
        (&r2, 14),
        (&r4, 7),
    ];
    let now = now_secs();
    for (rule, count) in seed {
        for i in 0..count {
            history.push(HistoryEntry {
                id: new_id(),
                batch_id: "demo".into(),
                rule_id: Some(rule.id.clone()),
                rule_name: rule.name.clone(),
                action_kind: rule
                    .actions
                    .first()
                    .map(|a| a.kind.clone())
                    .unwrap_or_default(),
                original_path: String::new(),
                result_path: String::new(),
                undo: None,
                reversible: false,
                status: "applied".into(),
                message: None,
                created_at: now - (i as u64 * 900),
            });
        }
    }

    Store {
        folders: vec![f1, f2],
        rules: vec![r1, r2, r4, r5, r6, r3],
        history,

        custom_tags: vec![CustomTag {
            name: "receipt".into(),
        }],
        settings: Settings::default(),
    }
}
